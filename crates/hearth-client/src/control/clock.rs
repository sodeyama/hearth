use crate::device::Device;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub struct ControllerClock {
    observed_at_ms: i64,
    started: Instant,
}

impl ControllerClock {
    pub(super) fn new(observed_at_ms: i64, started: Instant) -> Self {
        Self {
            observed_at_ms,
            started,
        }
    }

    pub fn observed(&self) -> i64 {
        self.observed_at_ms.div_euclid(1000)
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub(super) fn at(&self, elapsed: Duration) -> i64 {
        let ms = i64::try_from(elapsed.as_nanos().div_ceil(1_000_000)).unwrap_or(i64::MAX);
        self.observed_at_ms.saturating_add(ms).div_euclid(1000)
    }

    pub fn now(&self) -> i64 {
        self.at(self.elapsed())
    }

    pub fn fresh(&self, device: &Device) -> bool {
        device.fresh(self.observed()) && device.fresh(self.now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::Target;
    #[test]
    fn age_includes_the_request_and_a_future_report_stays_unverified() {
        let clock = ControllerClock::new(99_999, Instant::now());
        let mut d = Device {
            target: Target {
                id: "a".repeat(32),
                generation: 1,
            },
            fingerprint: "b".repeat(64),
            registered_at: 50,
            last_seen: Some(55),
            revoked_at: None,
            closed_through: 0,
            stop_revision: 0,
        };
        assert_eq!(clock.observed(), 99);
        assert!(d.fresh(clock.at(Duration::ZERO)));
        assert!(!d.fresh(clock.at(Duration::from_millis(1))));
        d.last_seen = Some(100);
        assert!(d.fresh(clock.at(Duration::from_secs(1))));
        assert!(!clock.fresh(&d));
    }
}
