use super::*;
use hearth_core::execution::ReservationFeed;
use std::path::PathBuf;

pub trait BoundSource: Enforcer {
    fn assigned(&self) -> Option<(Target, Sample)>;
}

struct Pin {
    root: PathBuf,
    target: Target,
    shutdown: NonZeroU64,
}

impl Pin {
    fn check(&self, source: &impl BoundSource) -> Result<Sample> {
        let expected = &self.target.reservation;
        let authorized = || {
            source.exclusive_pool() == Some(expected.pool)
                && source
                    .host_directory()
                    .canonicalize()
                    .is_ok_and(|d| d == self.root)
        };
        if !authorized() {
            return Err(Fault::Unavailable);
        }
        let (target, at) = source.assigned().ok_or(Fault::Unavailable)?;
        if !authorized() || target != self.target || !expected.current(at, self.shutdown) {
            return Err(Fault::Conflict);
        }
        Ok(at)
    }
}

#[must_use]
pub struct ReservationMonitor<S> {
    feed: ReservationFeed,
    pin: Pin,
    source: S,
}

impl<S: BoundSource> ReservationMonitor<S> {
    pub fn refresh(&mut self) -> Result<()> {
        let at = self
            .pin
            .check(&self.source)
            .inspect_err(|_| self.feed.revoke())?;
        if self.feed.refresh(at) {
            Ok(())
        } else {
            Err(Fault::Unavailable)
        }
    }

    pub fn revoke(&self) {
        self.feed.revoke()
    }
}

impl Prepared {
    pub fn monitor<S: BoundSource>(
        &mut self,
        book: &Book,
        source: S,
        max_silence: NonZeroU64,
    ) -> Result<ReservationMonitor<S>> {
        let pin = Pin {
            root: book.root.clone(),
            target: Target {
                reservation: self.claim.hold.reservation,
                attempt: Some(self.claim.attempt),
                unit: Some(self.unit),
            },
            shutdown: self.claim.window.shutdown_ms(),
        };
        let started = std::time::Instant::now();
        let first = (|| {
            let r = pin.target.reservation;
            if r.pool!=book.pool || !book.db.prepare(
                "SELECT 1 FROM holds WHERE ticket=?1 AND terms=?2 AND attempt=?3 AND unit=?4
                 AND exit IS NULL AND returned IS NULL"
            )?.exists(params![&r.ticket,encode(&r)?,&self.claim.attempt,&self.unit])?{
                return Err(Fault::Conflict);
            }
            pin.check(&source)
        })();
        let at = first.inspect_err(|_| {
            let _ = self
                .claim
                .window
                .observe(self.claim.hold.first, Observation::ReservationUnknown);
        })?;
        let feed = self
            .claim
            .window
            .monitor_reservation_since(at, max_silence, started)
            .ok_or(Fault::Unavailable)?;
        Ok(ReservationMonitor { feed, pin, source })
    }
}
