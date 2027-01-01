use super::*;
use super::{attempt::Attempt, live::is_held};
use hearth_client::{
    document::Signed,
    managed::{Ending, Handback, Surrender},
};

pub(super) fn verify_return(
    db: &Connection,
    a: &Attempt,
    proof: &Signed<Handback>,
    surrender: Option<&Signed<Surrender>>,
    at: i64,
) -> Result<()> {
    if a.entry.plan.order.body.is_isolated()
        && (proof.body.ending != Ending::NoStart || surrender.is_none())
    {
        return Err(denied());
    }
    let pin = &a.permission.policy.host;
    match surrender {
        Some(s) if s.gives_up(pin, &a.request, &a.decision, proof, at) => {}
        None if at >= a.award()?.permit.body.expires
            && proof.body.ending != Ending::Finished
            && proof.returned(pin, &a.request, &a.decision, at) => {}
        _ => return Err(denied()),
    }
    if let Some((start, recorded)) = super::start::stored(db, a)?
        && (proof.body.ending == Ending::NoStart
            || start.started.body.observed > proof.body.observed
            || recorded > at)
    {
        return Err(denied());
    }
    Ok(())
}

impl Broker {
    fn configured_attempt_limit(&self) -> u32 {
        let limits = &self.config.policy;
        limits.max_failed_attempts.min(limits.failures_per_worker())
    }

    pub(super) fn active_attempt_limit(&self, db: &Connection) -> Result<u32> {
        let active: u32 = db
            .query_row(
                "SELECT owner_attempt_limit FROM controller_audience
             WHERE slot=1 AND domain=?1 AND owner_attempt_limit IS NOT NULL",
                [&self.config.domain],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(inconsistent)?;
        Ok(active.min(self.configured_attempt_limit()))
    }

    pub(in crate::broker) fn activate_attempt_limit(&self, db: &Connection) -> Result<()> {
        self.check_authority(db)?;
        let limit = self.configured_attempt_limit();
        stored_one(db.execute(
            "UPDATE controller_audience SET owner_attempt_limit=?1 WHERE slot=1 AND domain=?2",
            params![limit, self.config.domain],
        )?)?;
        db.execute(
            "UPDATE managed_slots SET state='closed' WHERE state='open' AND attempt>=?1",
            [limit],
        )?;
        let complete: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM controller_audience
                      WHERE slot=1 AND domain=?1 AND owner_attempt_limit=?2)
                AND NOT EXISTS(SELECT 1 FROM managed_slots
                      WHERE state='open' AND attempt>=?2)",
            params![self.config.domain, limit],
            |r| r.get(0),
        )?;
        if !complete {
            return Err(inconsistent());
        }
        Ok(())
    }

    pub fn reconcile_own(
        &self,
        proof: &Signed<Handback>,
        surrender: Option<&Signed<Surrender>>,
    ) -> Result<bool> {
        self.reconcile_at(proof, surrender, || chrono::Utc::now().timestamp_millis())
    }

    pub(super) fn reconcile_at(
        &self,
        proof: &Signed<Handback>,
        surrender: Option<&Signed<Surrender>>,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.transact(|db| self.reconcile_locked(db, proof, surrender, clock))
    }

    fn reconcile_locked(
        &self,
        db: &Connection,
        proof: &Signed<Handback>,
        surrender: Option<&Signed<Surrender>>,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.check_authority(db)?;
        let a = Attempt::read(db, &proof.body.grant)?;
        let pin = &a.permission.policy.host;
        let home = &pin.owner.guild;
        if home.domain != self.config.domain
            || home.key != self.control_key.as_ref().ok_or_else(denied)?.public_key()
        {
            return Err(denied());
        }
        let award = a.award()?;
        let g = &award.grant.body;
        let state = if surrender.is_some() {
            "surrendered"
        } else {
            "expired"
        };
        let evidence = serde_json::to_vec(&(proof, surrender)).map_err(|_| denied())?;
        let previous = db
            .query_row(
                "SELECT state,release,returned_ms FROM managed_attempts
            WHERE lease=?1 AND returned_ms IS NOT NULL",
                [&g.lease],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((saved, bytes, at)) = previous {
            if saved == state && bytes == evidence {
                verify_return(db, &a, proof, surrender, at)?;
                return Ok(false);
            }
            return Err(conflict("attempt already resolved"));
        }
        if !is_held(db, pin, award)? {
            return Err(denied());
        }
        let at = clock();
        verify_return(db, &a, proof, surrender, at)?;
        let done = "UPDATE managed_attempts SET release=?2,returned_ms=?3,state=?4
            WHERE lease=?1 AND returned_ms IS NULL AND state='held'
              AND NOT EXISTS(SELECT 1 FROM managed_receipts WHERE slot=?5)";
        let slot = &award.task.slot;
        let retry = g.attempt < self.active_attempt_limit(db)?;
        let next = if retry { "open" } else { "closed" };
        let reset =
            "UPDATE managed_slots SET state=?3 WHERE slot=?1 AND attempt=?2 AND state='held'";
        if db.execute(done, params![g.lease, evidence, at, state, slot])? != 1
            || db.execute(reset, params![slot, g.attempt, next])? != 1
        {
            return Err(conflict("attempt already resolved"));
        }
        Ok(true)
    }
}
