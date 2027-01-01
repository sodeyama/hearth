use super::*;
mod monitor;
use hearth_core::execution::{Action, Limits, Observation, Permit, Window};
pub use monitor::{BoundSource, ReservationMonitor};

pub trait Guard: Enforcer {
    type Running;
    fn start_guarded(&mut self, target: Target, window: Window) -> Result<Self::Running>;
}

pub struct Claim {
    hold: Hold,
    attempt: Fingerprint,
    window: Window,
}

impl Claim {
    pub(super) fn before_fetch(
        &mut self,
        book: &mut Book,
        check: impl FnOnce(&Path, &Reservation) -> Result<Sample>,
    ) -> Result<()> {
        let r = self.hold.reservation();
        let tx = book
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        schedule::check(&tx, r, Some(self.hold.shutdown_ms()))?;
        if r.pool != book.pool
            || !tx
                .prepare(
                    "SELECT 1 FROM holds WHERE terms=?1 AND attempt=?2
                     AND unit IS NULL AND exit IS NULL AND returned IS NULL",
                )?
                .exists(params![encode(r)?, &self.attempt])?
        {
            return Err(Fault::Conflict);
        }
        let at = check(&book.root, r)?;
        if self.window.observe(at, Observation::Valid) != Action::MayStart {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn trial_window(&mut self) -> &mut Window {
        &mut self.window
    }
}

pub struct Prepared {
    claim: Claim,
    unit: Fingerprint,
}

impl Book {
    pub fn bind(
        &mut self,
        hold: Hold,
        attempt: Fingerprint,
        limits: Limits,
        permit: Permit,
        source: &impl Enforcer,
    ) -> Result<Claim> {
        self.bind_after(hold, attempt, limits, permit, source, None)
    }

    pub(super) fn bind_after(
        &mut self,
        hold: Hold,
        attempt: Fingerprint,
        limits: Limits,
        permit: Permit,
        source: &impl Enforcer,
        checked: Option<Sample>,
    ) -> Result<Claim> {
        let reservation = &hold.reservation;
        if reservation.pool != self.pool
            || attempt == [0; 32]
            || limits.shutdown_ms < hold.shutdown
            || limits.valid_from_ms < reservation.begins_ms
            || limits.lease_end_ms > reservation.ends_ms
            || limits.reservation_end_ms != Some(reservation.ends_ms)
        {
            return Err(Fault::Conflict);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let issued = schedule::check(&tx, reservation, Some(hold.shutdown))?;
        let changed=tx.execute("UPDATE holds SET attempt=?1 WHERE terms=?2 AND attempt IS NULL AND exit IS NULL AND returned IS NULL",params![&attempt,encode(reservation)?])?;
        if changed != 1 {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        let at = observe(&self.root, reservation, limits.shutdown_ms, source)?;
        let mut window = Window::after_booking(
            limits,
            permit,
            issued.map_or(hold.first, |t| t.issued),
            hold.first,
            checked.unwrap_or(at),
        )
        .ok_or(Fault::Unavailable)?;
        if checked.is_some() && window.observe(at, Observation::Valid) != Action::MayStart {
            return Err(Fault::Unavailable);
        }
        Ok(Claim {
            hold,
            attempt,
            window,
        })
    }

    pub fn prepare(&mut self, claim: Claim, unit: Fingerprint) -> Result<Prepared> {
        let reservation = claim.hold.reservation;
        if unit == [0; 32] || reservation.pool != self.pool {
            return Err(Fault::Conflict);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        schedule::check(&tx, &reservation, Some(claim.hold.shutdown))?;
        let changed=tx.execute("UPDATE holds SET unit=?1 WHERE terms=?2 AND attempt=?3 AND unit IS NULL AND exit IS NULL AND returned IS NULL",
            params![&unit,encode(&reservation)?,&claim.attempt])?;
        if changed != 1 {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(Prepared { claim, unit })
    }

    pub fn launch<G: Guard>(&mut self, prepared: Prepared, guard: &mut G) -> Result<G::Running> {
        let Prepared {
            claim:
                Claim {
                    hold,
                    attempt,
                    mut window,
                },
            unit,
        } = prepared;
        let reservation = hold.reservation;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if reservation.pool != self.pool
            || !tx
                .prepare(
                    "SELECT 1 FROM holds WHERE terms=?1 AND attempt=?2 AND unit=?3
            AND exit IS NULL AND returned IS NULL",
                )?
                .exists(params![encode(&reservation)?, &attempt, &unit])?
        {
            return Err(Fault::Conflict);
        }
        schedule::check(&tx, &reservation, Some(hold.shutdown))?;
        let at = observe(&self.root, &reservation, hold.shutdown, guard)?;
        if window.observe(at, Observation::Valid) != Action::MayStart {
            return Err(Fault::Unavailable);
        }
        let target = Target {
            reservation,
            attempt: Some(attempt),
            unit: Some(unit),
        };
        guard.start_guarded(target, window)
    }
}
