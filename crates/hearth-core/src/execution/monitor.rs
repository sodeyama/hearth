use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
struct Anchor {
    taken: Instant,
    at_ms: u64,
}

impl Anchor {
    fn deadline(self, until: u64) -> Option<Instant> {
        self.taken
            .checked_add(Duration::from_millis(until.checked_sub(self.at_ms)?))
    }
    fn live(self, until: u64) -> bool {
        self.deadline(until)
            .is_some_and(|limit| Instant::now() < limit)
    }
}

#[derive(Debug)]
pub(super) struct Guard {
    anchor: Anchor,
    current: Arc<AtomicU64>,
    accepted: u64,
    gap: NonZeroU64,
}

impl Guard {
    pub(super) fn check(&mut self, now: u64) -> bool {
        let published = self.current.load(Ordering::Acquire);
        let prior = self.accepted.min(published);
        let live = now < prior && self.anchor.live(prior);
        self.accepted = published.min(now.saturating_add(self.gap.get()));
        live
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.current.store(0, Ordering::Release);
    }
}

#[must_use]
pub struct ReservationFeed {
    anchor: Anchor,
    current: Arc<AtomicU64>,
    gap: NonZeroU64,
    clock: Window,
}

impl Drop for ReservationFeed {
    fn drop(&mut self) {
        self.revoke();
    }
}

fn end(at: Sample, gap: NonZeroU64, window: &Window) -> Option<u64> {
    let stop = i128::from(window.limits.reservation_end_ms?)
        - window.worst_offset
        - i128::from(window.shutdown_ms().get());
    let until = at
        .monotonic_ms
        .checked_add(gap.get())?
        .min(u64::try_from(stop).ok()?);
    (at.monotonic_ms < until).then_some(until)
}

impl ReservationFeed {
    pub fn revoke(&self) {
        self.current.store(0, Ordering::Release);
    }

    pub fn refresh(&mut self, at: Sample) -> bool {
        let old = self.current.load(Ordering::Acquire);
        if at.monotonic_ms < old
            && self.anchor.live(old)
            && self.clock.advance_clock(at).is_some()
            && let Some(next) = end(at, self.gap, &self.clock)
            && self
                .current
                .compare_exchange(old, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            self.clock.sample = at;
            return true;
        }
        self.revoke();
        false
    }
}

impl Window {
    pub fn observation_ms(&self) -> Option<u64> {
        self.monitor
            .as_ref()
            .map(|g| g.accepted.min(g.current.load(Ordering::Acquire)))
    }

    pub fn observation_deadline(&self) -> Option<Instant> {
        self.monitor
            .as_ref()?
            .anchor
            .deadline(self.observation_ms()?)
    }

    pub fn next_check_ms(&self) -> u64 {
        self.observation_ms()
            .map_or(self.cutoff_ms(), |v| v.min(self.cutoff_ms()))
    }

    pub fn max_silence_ms(&self) -> Option<NonZeroU64> {
        self.monitor.as_ref().map(|g| g.gap)
    }

    pub fn monitor_reservation(&mut self, at: Sample, gap: NonZeroU64) -> Option<ReservationFeed> {
        self.monitor_reservation_since(at, gap, Instant::now())
    }

    pub fn monitor_reservation_since(
        &mut self,
        at: Sample,
        gap: NonZeroU64,
        taken: Instant,
    ) -> Option<ReservationFeed> {
        let anchor = Anchor {
            taken,
            at_ms: at.monotonic_ms,
        };
        if taken <= Instant::now()
            && !self.running
            && self.monitor.is_none()
            && self.limits.reservation_end_ms.is_some()
            && gap <= self.shutdown_ms()
            && self.observe(at, Observation::Valid) == Action::MayStart
            && let Some(accepted) = end(at, gap, self)
            && anchor.live(accepted)
        {
            let clock = Self {
                binding: None,
                monitor: None,
                ..*self
            };
            let current = Arc::new(AtomicU64::new(accepted));
            self.monitor = Some(Guard {
                anchor,
                current: current.clone(),
                accepted,
                gap,
            });
            return Some(ReservationFeed {
                anchor,
                current,
                gap,
                clock,
            });
        }
        self.monitor.take();
        self.vetoed = true;
        None
    }
}
