use super::{Fault, Result, SecretKey, Store, TransactionBehavior};
use crate::setup::reservations::{Book, Conditions, Selection, Target, WorkerCheck};
use hearth_client::{device::Device, managed::Registration};
use hearth_core::execution::Sample;

pub struct WorkerReview<'a> {
    pub name: &'a str,
    pub registration: &'a Registration,
    pub controller: &'a hearth_daemon::Broker,
    pub device: &'a Device,
    pub selection: Selection<'a>,
    pub key: &'a SecretKey,
}

impl WorkerReview<'_> {
    pub fn evaluate(
        &self,
        db: &mut Store,
        book: &mut Book,
        active: Option<&Target>,
        sample: Conditions<'_>,
        mut clock: impl FnMut() -> Sample,
    ) -> Result<i64> {
        let tx = db
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let s = self.selection;
        let (profile, e, barrier) = super::confirmed(&tx, &db.root, self.name, s.profile_revision)?;
        let (device, enrolled_ms) = self
            .controller
            .execution_registration(s.pin, self.registration)
            .map_err(|_| Fault::Unavailable)?;
        if device != *self.device
            || e.pairing != self.registration.pairing
            || self.key.public_key() != s.pin.device.execution
            || e.closed != s.terms.stop_revision
            || self.device.stop_revision != e.closed
            || self.device.closed_through != e.closed
            || s.terms.local_barrier != barrier
            || !self.registration.matches(s.pin, self.device, enrolled_ms)
        {
            return Err(Fault::Unavailable);
        }
        let at = clock();
        let early = at
            .unix_ms
            .checked_sub(i64::from(at.error_ms))
            .ok_or(Fault::Unavailable)?;
        let late = at
            .unix_ms
            .checked_add(i64::from(at.error_ms))
            .ok_or(Fault::Unavailable)?;
        if enrolled_ms > s.terms.begins
            || enrolled_ms > early
            || ![early, late]
                .iter()
                .all(|&m| super::recent(&e, m) && self.device.fresh(m.div_euclid(1000)))
        {
            return Err(Fault::Unavailable);
        }
        let horizon = e
            .last
            .zip(self.device.last_seen)
            .and_then(|(local, remote)| local.min(remote).checked_add(hearth_client::device::FRESH))
            .and_then(|s| s.checked_mul(1000))
            .ok_or(Fault::Unavailable)?;
        let check = WorkerCheck {
            selection: s,
            profile: &profile,
            revision: s.profile_revision,
            conditions: sample,
            active,
            at,
        };
        let end = book.worker_conditions_through(&check)?;
        let after = clock();
        let end = end.min(horizon);
        if !after.follows(at)
            || after
                .unix_ms
                .checked_add(i64::from(after.error_ms))
                .is_none_or(|m| m >= end)
        {
            return Err(Fault::Unavailable);
        }
        let end = end.min(book.worker_conditions_through(&WorkerCheck { at: after, ..check })?);
        tx.commit()?;
        Ok(end)
    }
}
