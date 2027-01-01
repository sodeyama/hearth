use super::*;
use hearth_client::{
    document::{Record, Signed},
    managed::{
        Request,
        trial::{Dispatch, Endorsement, Requirement, TrialPoll, TrialReply},
    },
};
use hearth_core::SecretKey;
use hearth_daemon::Broker;

pub trait TrialAuthority: Enforcer {
    fn endorse(
        &self,
        item: &Intent,
        claim: &Signed<Dispatch>,
        request: &Request,
    ) -> Option<Signed<Endorsement>>;
}

impl Intent {
    fn current_for(&self, request: &Request, at: Sample) -> bool {
        let p = self.proposal();
        let Ok(minimum) = p.minimum_ms() else {
            return false;
        };
        at.follows(self.at())
            && p.reservation.current(at, minimum)
            && i128::from(at.unix_ms) + i128::from(at.error_ms) + i128::from(minimum.get())
                < i128::from(request.hold.body.expires)
            && request.current(&p.policy.host, at.unix_ms)
    }

    pub fn confirms(
        &self,
        claim: &Signed<Dispatch>,
        request: &Request,
        observed: &Reservation,
        at: Sample,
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
            && self.current_for(request, at)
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
            || !item.current_for(&request, at)
            || check
                .conditions
                .sample_deadline(check.profile, &p.policy, at)
                .is_none()
            || h.issued < claimed.hold.first_sample().unix_ms
        {
            return Err(Fault::Unavailable);
        }
        let checked = item.check_active_budget(&tx, check, at).and_then(|()| {
            let terms = Requirement {
                intent: item.id().into(),
                minimum_ms: p.minimum_ms()?.get(),
            };
            TrialPoll::sign(
                &p.admission,
                &p.approval,
                &p.policy,
                request,
                terms,
                key,
                |claim, request| source.endorse(item, claim, request),
            )
            .ok_or(Fault::InvalidResponse)
        });
        let poll = match checked {
            Ok(poll) => poll,
            Err(error) => {
                tx.commit()?;
                return Err(error);
            }
        };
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

    pub fn remember_dispatch(
        &mut self,
        holder: Holder,
        item: &Intent,
        answer: &TrialReply,
    ) -> Result<()> {
        self.save_dispatch(holder, item, answer, None)
    }

    fn save_dispatch(
        &mut self,
        holder: Holder,
        item: &Intent,
        answer: &TrialReply,
        looked_up: Option<&TrialPoll>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (poll, known) = journal(&tx, self.pool, holder, item)?;
        let p = item.proposal();
        if !answer.matches(&poll, &p.admission, &p.approval, &p.policy) {
            return Err(Fault::InvalidResponse);
        }
        if let Some(previous) = known {
            return if &previous == answer {
                Ok(())
            } else {
                Err(Fault::Conflict)
            };
        }
        let reservation = &p.reservation;
        if let Some(queried) = looked_up {
            if queried != &poll {
                return Err(Fault::Conflict);
            }
        } else {
            schedule::check(&tx, reservation, Some(p.shutdown_ms))?.ok_or(Fault::Unavailable)?;
        }
        if tx.execute(
            "UPDATE holds SET attempt=?1 WHERE ticket=?2 AND terms=?3 AND attempt IS NULL
             AND unit IS NULL AND exit IS NULL AND returned IS NULL",
            params![attempt(answer)?, &reservation.ticket, encode(reservation)?],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        if tx.execute(
            "UPDATE trial_intents SET decision=?1 WHERE id=?2 AND decision IS NULL AND closed=0",
            params![encode(answer)?, item.id()],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn recover_dispatch(
        &mut self,
        holder: Holder,
        item: &Intent,
        home: &Broker,
        key: &SecretKey,
    ) -> Result<Option<TrialReply>> {
        let tx = self.db.transaction()?;
        let (poll, known) = journal(&tx, self.pool, holder, item)?;
        tx.commit()?;
        if known.is_some() {
            return Ok(known);
        }
        let answer = lookup(&poll, home, key, item.proposal())?;
        if let Some(reply) = &answer {
            self.save_dispatch(holder, item, reply, Some(&poll))?;
        }
        Ok(answer)
    }
}

pub(super) fn journal(
    db: &Connection,
    pool: Pool,
    holder: Holder,
    item: &Intent,
) -> Result<(TrialPoll, Option<TrialReply>)> {
    item.validate(holder, pool)?;
    if !matches!(
        decision::state(db, item)?,
        State::Claimed | State::Released | State::Closed
    ) {
        return Err(Fault::Conflict);
    }
    let (raw, result) = db.query_row(
        "SELECT poll,decision FROM trial_intents WHERE id=?1 AND poll IS NOT NULL",
        [item.id()],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
    )?;
    let poll: TrialPoll = decode(&raw)?;
    let outcome: Option<TrialReply> = result.as_deref().map(decode).transpose()?;
    let p = item.proposal();
    if poll.claim.body.intent != item.id()
        || !p.reservation.matches(&poll.request.hold.body)
        || poll.claim.body.minimum_ms != p.minimum_ms()?.get()
        || !poll.matches(&p.admission, &p.approval, &p.policy)
        || outcome
            .as_ref()
            .is_some_and(|r| !r.matches(&poll, &p.admission, &p.approval, &p.policy))
    {
        return Err(Fault::InvalidResponse);
    }
    let target = release::target(db, &p.reservation)?;
    if target.unit.is_some()
        || target.attempt != outcome.as_ref().map(attempt).transpose()?.flatten()
    {
        return Err(Fault::Conflict);
    }
    Ok((poll, outcome))
}

fn attempt(reply: &TrialReply) -> Result<Option<Fingerprint>> {
    reply
        .decision
        .award
        .as_ref()
        .map(|a| {
            let reference = a.grant.body.reference();
            let mut id = [0; 32];
            hex::decode_to_slice(reference, &mut id).map_err(|_| Fault::InvalidResponse)?;
            Ok(id)
        })
        .transpose()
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
    if sent {
        let (_, reply) = journal(db, r.pool, r.holder, &item)?;
        reply.ok_or(Fault::Unavailable)?;
    } else if target.attempt.is_some()
        || !db.query_row(
            "SELECT cancelled FROM bookings WHERE ticket=?1 AND terms=?2",
            params![&r.ticket, encode(r)?],
            |row| row.get::<_, bool>(0),
        )?
        || !matches!(
            decision::state(db, &item)?,
            State::Claimed | State::Released | State::Closed
        )
    {
        return Err(Fault::Conflict);
    }
    Ok(())
}

pub(super) fn lookup(
    poll: &TrialPoll,
    home: &Broker,
    key: &SecretKey,
    p: &Proposal,
) -> Result<Option<TrialReply>> {
    let now = || chrono::Utc::now().timestamp_millis();
    let q = poll
        .inquire(crate::setup::store::id()?, now(), key)
        .ok_or(Fault::InvalidResponse)?;
    let answer = home
        .lookup_dispatch(poll, &q)
        .map_err(|_| Fault::Unavailable)?;
    if !answer.answers(poll, &q, now(), &p.admission, &p.approval, &p.policy) {
        return Err(Fault::InvalidResponse);
    }
    Ok(answer.body.decision)
}
