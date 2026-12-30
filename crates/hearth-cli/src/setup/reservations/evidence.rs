use super::*;
use hearth_client::{
    document::{Record, Signed},
    managed::{Disposition, Ending as Outcome, Handback, Request},
};

impl Book {
    pub fn verified_return(
        &self,
        request: &Request,
        decision: &Disposition,
        proof: &Signed<Handback>,
        now: i64,
    ) -> Result<Receipt> {
        let h = &request.hold.body;
        if !proof.returned(&h.host, request, decision, now) {
            return Err(Fault::InvalidResponse);
        }
        let sql = "SELECT terms,exit,returned FROM holds
            WHERE epoch=?1 AND exit IS NOT NULL AND returned IS NOT NULL";
        let (terms, exit, raw) = self.db.query_row(sql, [h.epoch], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let reserved: Reservation = decode(&terms)?;
        let receipt: Receipt = decode(&raw)?;
        let exit: Exit = decode(&exit)?;
        let target = self.target(&reserved)?;
        let result = &proof.body;
        let pairing = match (result.ending, exit.ending) {
            (Outcome::NoStart, Ending::NeverStarted) => true,
            (Outcome::Finished | Outcome::Interrupted, Ending::Reaped) => {
                target.unit.is_some() && target.attempt.is_some()
            }
            _ => false,
        };
        if reserved.pool != self.pool
            || !reserved.matches(h)
            || !pairing
            || exit.target != target
            || receipt.exit != exit
            || target
                .attempt
                .is_some_and(|v| hex::encode(v) != result.grant)
            || target.unit.map(hex::encode).unwrap_or_default() != result.unit
            || hex::encode(exit.proof) != result.exit
            || hex::encode(receipt.confirmation) != result.confirmation
        {
            return Err(Fault::Conflict);
        }
        let grant = decision
            .award
            .as_ref()
            .ok_or(Fault::InvalidResponse)?
            .grant
            .body
            .reference();
        if grant != result.grant {
            return Err(Fault::Conflict);
        }
        Ok(receipt)
    }
}

impl Book {
    pub fn check_stop_return(
        &self,
        gate: &impl Enforcer,
        run: &hearth_client::managed::OwnerRun<'_>,
        barrier: &hearth_client::managed::Barrier,
        floor: u32,
        handback: &Signed<Handback>,
        report: &Signed<hearth_client::managed::Cessation>,
    ) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        self.match_stop_return(gate, run, barrier, floor, handback, report)?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn match_stop_return(
        &self,
        gate: &impl Enforcer,
        run: &hearth_client::managed::OwnerRun<'_>,
        barrier: &hearth_client::managed::Barrier,
        floor: u32,
        handback: &Signed<Handback>,
        report: &Signed<hearth_client::managed::Cessation>,
    ) -> Result<()> {
        use hearth_client::managed::{Kind, Stage};
        let pin = &run.policy.host;
        let a = run.reply.award.as_ref().ok_or(Fault::InvalidResponse)?;
        let g = &a.grant.body;
        let p = &report.body;
        if &barrier.host != pin
            || barrier.mode != Kind::Intake
            || barrier.revision <= run.policy.stop_revision
            || barrier.grant != g.reference()
            || barrier.attempt != g.attempt
            || barrier.reservation != g.reservation
            || p.local_barrier < floor.max(run.policy.local_barrier)
            || p.stage != Stage::Returned
            || p.exit != handback.body.exit
            || p.handback != handback.body.reference()
            || barrier.digest().as_ref() != Some(&p.barrier)
            || !report.authentic(&pin.device.execution)
            || run
                .reply
                .verify_own(run.plan, run.policy, run.request)
                .is_none()
        {
            return Err(Fault::InvalidResponse);
        }
        if gate.host_directory().canonicalize()? != self.root
            || gate.exclusive_pool() != Some(self.pool)
            || self.outstanding()?.is_some()
        {
            return Err(Fault::Unavailable);
        }
        self.verified_return(run.request, run.reply, handback, p.observed)?;
        Ok(())
    }
}
