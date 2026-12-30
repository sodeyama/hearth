use super::*;
use std::time::Instant;

#[derive(Default)]
pub(in crate::broker) struct Clock {
    epoch: Option<(String, Instant, i64)>,
    sampled: Option<Instant>,
    highest: i64,
}

pub(in crate::broker::managed) struct Stamp {
    pub(super) session: String,
    pub(super) mono: i64,
    pub(in crate::broker::managed) now: i64,
}

impl Clock {
    pub(in crate::broker::managed) fn observe(
        &mut self,
        wall: i64,
        sample: Instant,
    ) -> Result<Stamp> {
        let invalid = self.sampled.is_some_and(|last| sample < last)
            || wall <= 0
            || self.highest > wall
            || self.epoch.as_ref().is_some_and(|(_, base, start)| {
                let Some(elapsed) = sample.checked_duration_since(*base) else {
                    return true;
                };
                u128::from(wall.abs_diff(*start)).abs_diff(elapsed.as_millis()) > 1000
            });
        self.highest = self.highest.max(wall);
        self.sampled = Some(sample);
        if invalid {
            self.epoch = None;
            return Err(denied());
        }
        if self.epoch.is_none() {
            self.epoch = Some((crate::random_id()?, sample, wall));
        }
        let (session, base, _) = self.epoch.as_ref().ok_or_else(denied)?;
        let mono = i64::try_from(sample.duration_since(*base).as_millis()).map_err(|_| denied())?;
        Ok(Stamp {
            session: session.clone(),
            mono,
            now: wall,
        })
    }
}

impl Broker {
    pub(in crate::broker::managed) fn directory_time(&self, now: i64) -> Result<Stamp> {
        self.capacity_clock
            .lock()
            .map_err(|_| denied())?
            .observe(now, Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn a_lost_epoch_cannot_come_back_when_time_catches_up() {
        let mut clock = Clock::default();
        let t = Instant::now();
        let mut read = |ms: i64, at| clock.observe(100_000 + ms, t + Duration::from_millis(at));
        let first = read(1, 0).unwrap();
        let near = read(1001, 1100).unwrap();
        assert_eq!(first.session, near.session);
        assert_eq!(near.mono, 1100);
        assert!(read(1000, 1200).is_err());
        assert!(read(999, 1300).is_err());
        let next = read(2000, 1999).unwrap();
        assert_ne!(first.session, next.session);
        assert!(read(8000, 3000).is_err());
        let last = read(8001, 3001).unwrap();
        assert_ne!(next.session, last.session);
        assert!(read(8002, 2999).is_err());
    }
}
