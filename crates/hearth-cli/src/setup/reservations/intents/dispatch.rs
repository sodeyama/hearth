use super::*;
use hearth_client::{
    document::{Record, Signed},
    managed::{
        Request,
        trial::{Dispatch, Endorsement, Requirement, TrialPoll},
    },
};
use hearth_core::SecretKey;

pub trait TrialAuthority: Enforcer {
    fn endorse(
        &self,
        item: &Intent,
        claim: &Signed<Dispatch>,
        request: &Request,
    ) -> Option<Signed<Endorsement>>;
}

impl Intent {
    pub fn confirms(
        &self,
        claim: &Signed<Dispatch>,
        request: &Request,
        observed: &Reservation,
    ) -> bool {
        let p = self.proposal();
        let c = &claim.body;
        let h = &request.hold.body;
        let intent = p.admission.intent();
        p.reservation == *observed
            && observed.matches(h)
            && p.offer().ok().as_ref() == Some(&h.offer)
            && self.validate(observed.holder, observed.pool).is_ok()
            && c.intent == self.id()
            && c.admission == p.approval.body.admission
            && c.order == intent.order
            && c.job == intent.job
            && p.minimum_ms().is_ok_and(|ms| c.minimum_ms == ms.get())
            && c.poll == request.poll.body.reference()
            && request.authentic(&p.policy.host)
            && claim.authentic(&p.policy.host.device.execution)
    }
}

impl Book {
    pub fn prepare_trial_poll(
        &mut self,
        claimed: &Claimed,
        request: Request,
        key: &SecretKey,
        check: &WorkerCheck<'_>,
        source: &impl TrialAuthority,
    ) -> Result<TrialPoll> {
        let item = claimed.intent();
        let p = item.proposal();
        let r = claimed.reservation();
        let h = &request.hold.body;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if self.pool != r.pool
            || p.reservation != *r
            || !r.matches(h)
            || p.offer()? != h.offer
            || decision::state(&tx, item)? != State::Claimed
            || check.revision != p.profile_revision
            || check.selection.terms != &p.policy
            || !check.selection.fits(check.profile, check.revision, r.pool)
        {
            return Err(Fault::Conflict);
        }
        let stamp = schedule::check(&tx, r, Some(p.shutdown_ms))?.ok_or(Fault::Unavailable)?;
        let target = release::target(&tx, r)?;
        if check.active != Some(&target) || target.attempt.is_some() || target.unit.is_some() {
            return Err(Fault::Conflict);
        }
        let fresh: bool = tx.query_row(
            "SELECT EXISTS(
            SELECT 1 FROM trial_intents t JOIN holds h ON h.ticket=t.ticket
            WHERE t.id=?1 AND t.closed=0 AND t.poll IS NULL AND t.decision IS NULL
            AND h.exit IS NULL AND h.returned IS NULL)",
            [item.id()],
            |row| row.get(0),
        )?;
        if !fresh {
            return Err(Fault::Conflict);
        }
        let at = observe(&self.root, r, p.shutdown_ms, source)?;
        if !at.follows(check.at)
            || !check.at.follows(claimed.hold.first_sample())
            || !stamp.permits(r, at)
            || !r.current(at, p.minimum_ms()?)
            || check
                .conditions
                .sample_deadline(check.profile, &p.policy, at)
                .is_none()
            || h.issued < claimed.hold.first_sample().unix_ms
            || !request.current(&p.policy.host, at.unix_ms)
        {
            return Err(Fault::Unavailable);
        }
        let usage = usage::record(&tx, r.pool, check.profile, at, Some(r))?;
        if i128::from(usage.until_ms) + i128::from(p.shutdown_ms.get()) != i128::from(r.ends_ms) {
            return Err(Fault::Unavailable);
        }
        let terms = Requirement {
            intent: item.id().into(),
            minimum_ms: p.minimum_ms()?.get(),
        };
        let poll = TrialPoll::sign(
            &p.admission,
            &p.approval,
            &p.policy,
            request,
            terms,
            key,
            |claim, request| source.endorse(item, claim, request),
        )
        .ok_or(Fault::InvalidResponse)?;
        if tx.execute(
            "UPDATE trial_intents SET poll=?1 WHERE id=?2 AND poll IS NULL AND closed=0
          AND EXISTS(SELECT 1 FROM holds h WHERE h.ticket=trial_intents.ticket
          AND h.attempt IS NULL AND h.unit IS NULL AND h.exit IS NULL AND h.returned IS NULL)",
            params![encode(&poll)?, item.id()],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(poll)
    }
}

pub(in crate::setup::reservations) fn verify_target(
    db: &Connection,
    target: &Target,
) -> Result<()> {
    if !mode(db)? {
        return Ok(());
    }
    let r = &target.reservation;
    let (saved, sent, known) = db.query_row(
        "SELECT proposal,poll IS NOT NULL,decision IS NOT NULL FROM trial_intents WHERE ticket=?1",
        [&r.ticket],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, bool>(2)?,
            ))
        },
    )?;
    let item: Intent = decode(&saved)?;
    if item.proposal().reservation != *r || target.unit.is_some() || sent != known {
        return Err(Fault::Conflict);
    }
    if sent
        || target.attempt.is_some()
        || !matches!(
            decision::state(db, &item)?,
            State::Claimed | State::Released | State::Closed
        )
    {
        return Err(Fault::Conflict);
    }
    Ok(())
}
