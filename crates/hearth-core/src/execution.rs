use std::{num::NonZeroU64, sync::Arc};
mod monitor;
pub use monitor::ReservationFeed;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub unix_ms: i64,
    pub monotonic_ms: u64,
    pub error_ms: u32,
    pub wake_generation: u64,
}

impl Sample {
    fn earliest(self) -> Option<i64> {
        self.unix_ms.checked_sub(i64::from(self.error_ms))
    }

    fn latest(self) -> Option<i64> {
        self.unix_ms.checked_add(i64::from(self.error_ms))
    }

    fn offsets(self) -> Option<(i128, i128)> {
        let t = i128::from(self.monotonic_ms);
        Some((
            i128::from(self.earliest()?) - t,
            i128::from(self.latest()?) - t,
        ))
    }

    pub fn follows(self, previous: Self) -> bool {
        let Some((a, b)) = previous.offsets() else {
            return false;
        };
        self.monotonic_ms >= previous.monotonic_ms
            && self.unix_ms >= previous.unix_ms
            && self.wake_generation == previous.wake_generation
            && self.offsets().is_some_and(|(lo, hi)| lo <= b && hi >= a)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub valid_from_ms: i64,
    pub lease_end_ms: i64,
    pub consent_end_ms: i64,
    pub policy_end_ms: i64,
    pub reservation_end_ms: Option<i64>,
    pub shutdown_ms: NonZeroU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permit {
    pub sequence: u32,
    pub issued_ms: i64,
    pub expires_ms: i64,
}

impl Permit {
    fn cutoff(self, sample: Sample, limits: Limits, worst: i128) -> Option<u64> {
        let end = self
            .expires_ms
            .min(limits.lease_end_ms)
            .min(limits.consent_end_ms)
            .min(limits.policy_end_ms)
            .min(limits.reservation_end_ms.unwrap_or(i64::MAX));
        if self.issued_ms <= 0
            || limits.valid_from_ms <= 0
            || self.issued_ms < limits.valid_from_ms
            || self.issued_ms > sample.earliest()?
            || !(1..=60_000).contains(&self.expires_ms.checked_sub(self.issued_ms)?)
            || self.expires_ms > limits.lease_end_ms
        {
            return None;
        }
        let cutoff =
            u64::try_from(i128::from(end) - worst - i128::from(limits.shutdown_ms.get())).ok()?;
        (cutoff > sample.monotonic_ms).then_some(cutoff)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    Valid,
    BrokerOffline,
    Finish,
    ReservationLost,
    ReservationUnknown,
    GuardLost,
    Veto,
}

#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    MayStart,
    Continue,
    Decline,
    Interrupt,
}

#[derive(Debug)]
pub struct Window {
    binding: Option<Arc<()>>,
    monitor: Option<monitor::Guard>,
    limits: Limits,
    permit: Permit,
    possible_offsets: (i128, i128),
    worst_offset: i128,
    sample: Sample,
    cutoff: u64,
    running: bool,
    frozen: bool,
    vetoed: bool,
    reservation_stop: bool,
}

#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renewal {
    Applied,
    Ignored,
    Stopped(Action),
}

#[must_use]
pub struct WindowBinding(Arc<()>);

impl WindowBinding {
    pub fn matches(&self, window: &Window) -> bool {
        window
            .binding
            .as_ref()
            .is_some_and(|id| Arc::ptr_eq(id, &self.0))
    }
}

impl Window {
    pub fn binding(&mut self) -> WindowBinding {
        WindowBinding(self.binding.get_or_insert_with(Arc::default).clone())
    }

    pub fn new(limits: Limits, permit: Permit, sample: Sample) -> Option<Self> {
        Self::after(limits, permit, sample, sample)
    }

    pub fn after(limits: Limits, permit: Permit, first: Sample, sample: Sample) -> Option<Self> {
        Self::after_booking(limits, permit, first, first, sample)
    }

    pub fn after_booking(
        limits: Limits,
        permit: Permit,
        issued: Sample,
        claimed: Sample,
        sample: Sample,
    ) -> Option<Self> {
        if permit.sequence != 1 {
            return None;
        }
        let offsets = issued.offsets()?;
        let mut window = Self {
            binding: None,
            monitor: None,
            limits,
            permit,
            possible_offsets: offsets,
            worst_offset: offsets.1,
            sample: issued,
            cutoff: 0,
            running: false,
            frozen: false,
            vetoed: false,
            reservation_stop: false,
        };
        window.advance_clock(claimed)?;
        window.sample = claimed;
        window.cutoff = window.check_clock(sample)?;
        window.sample = sample;
        Some(window)
    }

    pub fn cutoff_ms(&self) -> u64 {
        self.cutoff
    }

    pub fn shutdown_ms(&self) -> NonZeroU64 {
        self.limits.shutdown_ms
    }

    pub fn lease_end_ms(&self) -> i64 {
        self.limits.lease_end_ms
    }

    pub fn carries(&self, permit: Permit) -> bool {
        self.permit == permit && !self.vetoed
    }

    fn check_clock(&mut self, now: Sample) -> Option<u64> {
        self.advance_clock(now)?;
        self.permit.cutoff(now, self.limits, self.worst_offset)
    }

    fn advance_clock(&mut self, now: Sample) -> Option<()> {
        let (lo, hi) = now.offsets()?;
        let (a, b) = self.possible_offsets;
        if !now.follows(self.sample) || lo > b || hi < a {
            return None;
        }
        self.possible_offsets = (lo.max(a), hi.min(b));
        self.worst_offset = self.worst_offset.max(hi);
        Some(())
    }

    pub fn stopped_on_reservation_loss(&self) -> bool {
        self.reservation_stop
    }

    pub fn observe(&mut self, now: Sample, observation: Observation) -> Action {
        if let Some(guard) = &mut self.monitor
            && !guard.check(now.monotonic_ms)
        {
            self.vetoed = true;
        }
        if !self.vetoed {
            match observation {
                Observation::Valid => {}
                Observation::BrokerOffline | Observation::Finish if self.running => {
                    self.frozen = true;
                }
                _ => self.vetoed = true,
            }
            match self.check_clock(now) {
                Some(limit) if now.monotonic_ms < self.cutoff => {
                    self.cutoff = self.cutoff.min(limit);
                    self.reservation_stop = self.running
                        && !self.frozen
                        && self.limits.reservation_end_ms.is_some()
                        && observation == Observation::ReservationLost
                        && now.monotonic_ms < self.cutoff;
                }
                _ => self.vetoed = true,
            }
            self.sample = now;
        }
        if self.vetoed {
            self.monitor.take();
        }
        match (self.vetoed, self.running) {
            (false, false) => Action::MayStart,
            (false, true) => Action::Continue,
            (true, false) => Action::Decline,
            (true, true) => Action::Interrupt,
        }
    }

    pub fn start(&mut self, now: Sample) -> bool {
        if self.observe(now, Observation::Valid) != Action::MayStart {
            return false;
        }
        self.running = true;
        true
    }

    pub fn shorten_reservation(&mut self, now: Sample, end: i64) -> Action {
        match self.limits.reservation_end_ms {
            Some(old) => self.limits.reservation_end_ms = Some(old.min(end)),
            None => self.vetoed = true,
        }
        self.observe(now, Observation::Valid)
    }

    pub fn renew(&mut self, now: Sample, next: Permit) -> Renewal {
        match self.observe(now, Observation::Valid) {
            action @ (Action::Interrupt | Action::Decline) => return Renewal::Stopped(action),
            Action::MayStart => return Renewal::Ignored,
            Action::Continue => {}
        }
        if self.frozen
            || self.permit.sequence.checked_add(1) != Some(next.sequence)
            || next.issued_ms <= self.permit.issued_ms
            || next.issued_ms >= self.permit.expires_ms
        {
            return Renewal::Ignored;
        }
        let Some(cutoff) = next.cutoff(now, self.limits, self.worst_offset) else {
            self.monitor.take();
            self.vetoed = true;
            return Renewal::Stopped(Action::Interrupt);
        };
        self.cutoff = cutoff;
        self.permit = next;
        Renewal::Applied
    }
}

#[cfg(test)]
mod tests;
