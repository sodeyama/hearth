use super::*;
use hearth_core::names::is_lower_hex;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
mod tests;

pub const OUTER_LIMIT: Duration = Duration::from_millis(800);

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Allocation {
    authority: String,
    host: String,
    account: String,
    allocation: String,
    generation: String,
    pool: String,
    gpu_count: u32,
    begins_ms: i64,
    ends_ms: i64,
}

impl Allocation {
    fn covers(&self, r: &Reservation) -> bool {
        self.gpu_count == 1
            && r.pool.valid()
            && r.ticket != [0; 16]
            && r.epoch > 0
            && self.pool == hex::encode(r.pool.physical)
            && self.begins_ms > 0
            && self.begins_ms <= r.begins_ms
            && r.begins_ms < r.ends_ms
            && r.ends_ms <= self.ends_ms
            && [
                &self.authority,
                &self.host,
                &self.account,
                &self.allocation,
                &self.generation,
                &self.pool,
            ]
            .into_iter()
            .all(|s| is_lower_hex(s, 64) && s.bytes().any(|b| b != b'0'))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllocationReply {
    challenge: String,
    active: bool,
    terms: Allocation,
}

#[derive(Clone, Copy)]
enum Phase {
    Pending,
    Fresh { start: Instant, until: Instant },
    Lost,
    Inactive(Instant, SystemTime),
}

impl Phase {
    fn close(&mut self) {
        if !matches!(self, Self::Inactive(..)) {
            *self = Self::Lost;
        }
    }
}

pub struct OuterWatch {
    pin: Allocation,
    ticket: Reservation,
    phase: Mutex<Phase>,
}

impl OuterWatch {
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    pub(crate) fn terms(&self) -> &Allocation {
        &self.pin
    }

    pub fn bind(pin: Allocation, ticket: Reservation) -> Option<(Arc<Self>, AllocationProbe)> {
        if !pin.covers(&ticket) {
            return None;
        }
        let watch = Arc::new(Self {
            pin,
            ticket,
            phase: Mutex::new(Phase::Pending),
        });
        Some((watch.clone(), AllocationProbe(watch)))
    }

    pub fn covers(&self, ticket: Reservation) -> bool {
        self.ticket == ticket && self.current()
    }

    pub fn current(&self) -> bool {
        self.check(Instant::now)
    }

    pub fn observed_inactive(&self) -> bool {
        self.inactive_at().is_some()
    }

    pub fn inactive_at(&self) -> Option<(Instant, SystemTime)> {
        match *self.phase.lock().ok()? {
            Phase::Inactive(at, wall) => Some((at, wall)),
            _ => None,
        }
    }

    fn check(&self, clock: impl FnOnce() -> Instant) -> bool {
        let Ok(mut phase) = self.phase.lock() else {
            return false;
        };
        let now = clock();
        if matches!(*phase, Phase::Fresh { start, until } if start <= now && now < until) {
            return true;
        }
        phase.close();
        false
    }

    fn close(&self) {
        if let Ok(mut phase) = self.phase.lock() {
            phase.close();
        }
    }

    fn apply(
        &self,
        challenge: &str,
        start: Instant,
        reply: Option<AllocationReply>,
        clock: impl FnOnce() -> Instant,
    ) -> bool {
        let Ok(mut phase) = self.phase.lock() else {
            return false;
        };
        let old = *phase;
        phase.close();
        let now = clock();
        let Some(until) = start.checked_add(OUTER_LIMIT) else {
            return false;
        };
        let ok = match old {
            Phase::Pending => true,
            Phase::Fresh {
                start: prev,
                until: end,
            } => start > prev && now < end,
            Phase::Lost | Phase::Inactive(..) => false,
        };
        if !ok || now < start || now >= until {
            return false;
        }
        let Some(reply) = reply.filter(|r| r.challenge == challenge && r.terms == self.pin) else {
            return false;
        };
        if !reply.active {
            if matches!(old, Phase::Fresh { .. }) {
                *phase = Phase::Inactive(now, SystemTime::now());
            }
            return false;
        }
        *phase = Phase::Fresh { start, until };
        true
    }
}

#[must_use]
pub struct AllocationProbe(Arc<OuterWatch>);

impl AllocationProbe {
    pub fn refresh(&mut self, ask: impl FnOnce(&str) -> Option<AllocationReply>) -> bool {
        {
            let Ok(mut phase) = self.0.phase.lock() else {
                return false;
            };
            match *phase {
                Phase::Pending => (),
                Phase::Fresh { until, .. } if Instant::now() < until => (),
                _ => {
                    phase.close();
                    return false;
                }
            }
        }
        let Ok(challenge) = crate::setup::store::id() else {
            self.0.close();
            return false;
        };
        let start = Instant::now();
        let reply = ask(&challenge);
        self.0.apply(&challenge, start, reply, Instant::now)
    }
}

impl Drop for AllocationProbe {
    fn drop(&mut self) {
        self.0.close();
    }
}
