use super::*;
use hearth_daemon::ActiveContainer;

impl<H: Authority> Assignment<'_, H> {
    pub fn authorize_container(
        &self,
        book: &mut Book,
        guard: &impl ManagedGuard,
        target: Target,
        unit: &mut ActiveContainer,
    ) -> Result<()> {
        let result = self.under_hold(book, guard, target, |run, id| {
            unit.authorize_input(&run, id)
                .then_some(())
                .ok_or(Fault::Unavailable)
        });
        if result.is_err() {
            unit.control().interrupt();
        }
        result
    }

    pub(in crate::setup::reservations) fn under_hold(
        &self,
        book: &mut Book,
        guard: &impl ManagedGuard,
        target: Target,
        act: impl FnOnce(OwnerRun<'_>, Fingerprint) -> Result<()>,
    ) -> Result<()> {
        let tx = book
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reservation = &target.reservation;
        let attempt = target.attempt.ok_or(Fault::Unavailable)?;
        let unit = target.unit.ok_or(Fault::Unavailable)?;
        let award = self.reply.award.as_ref().ok_or(Fault::Unavailable)?;
        if reservation.pool != book.pool
            || guard.host_directory().canonicalize()? != book.root
            || hex::encode(attempt) != award.grant.body.reference()
            || !tx
                .prepare(
                    "SELECT 1 FROM holds WHERE terms=?1 AND attempt=?2 AND unit=?3
                AND exit IS NULL AND returned IS NULL",
                )?
                .exists(params![encode(reservation)?, &attempt, &unit])?
        {
            return Err(Fault::Conflict);
        }
        let issued = schedule::check(&tx, reservation, None)?;
        let opened = guard.open_view().ok_or(Fault::Unavailable)?;
        let (_, at) = self.authorize(reservation, guard)?;
        if guard.open_view().as_ref() != Some(&opened) {
            return Err(Fault::Unavailable);
        }
        let policy = opened.consent;
        self.home.authorize(self.run(policy), || {
            let (live, sample) = guard.live(reservation.ticket).ok_or(Fault::Unavailable)?;
            let expires = award.permit.body.expires;
            if live != *reservation
                || guard.exclusive_pool() != Some(book.pool)
                || guard.host_directory().canonicalize()? != book.root
                || guard.open_view().as_ref() != Some(&opened)
                || !sample.follows(at)
                || issued
                    .is_some_and(|t| !t.permits(reservation, at) || !t.permits(reservation, sample))
                || sample
                    .unix_ms
                    .checked_add(i64::from(sample.error_ms))
                    .is_none_or(|now| now >= expires)
            {
                return Err(Fault::Unavailable);
            }
            act(self.run(policy), unit)
        })
    }
}
