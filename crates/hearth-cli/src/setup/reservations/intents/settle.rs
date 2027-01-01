use super::*;
use hearth_client::{
    document::Signed,
    managed::{
        Ending as Outcome, Handback, Surrender,
        trial::{TrialPoll, TrialReply},
    },
};
use hearth_daemon::Broker;

type Evidence = (Signed<Handback>, Signed<Surrender>);

impl Book {
    pub fn retain_surrender(
        &mut self,
        holder: Holder,
        item: &Intent,
        proof: &Signed<Handback>,
        release: &Signed<Surrender>,
    ) -> Result<()> {
        let evidence = (proof.clone(), release.clone());
        self.surrender_record(holder, item, Some(&evidence))?;
        Ok(())
    }

    fn surrender_record(
        &mut self,
        holder: Holder,
        item: &Intent,
        new: Option<&Evidence>,
    ) -> Result<(TrialPoll, TrialReply, Evidence)> {
        let saved = self
            .db
            .query_row(
                "SELECT settlement FROM trial_intents WHERE id=?1",
                [item.id()],
                |r| r.get::<_, Option<String>>(0),
            )?
            .map(|raw| decode::<Evidence>(&raw))
            .transpose()?;
        let evidence = new.or(saved.as_ref()).ok_or(Fault::Unavailable)?;
        if saved.as_ref().is_some_and(|old| old != evidence) {
            return Err(Fault::Conflict);
        }
        let (proof, surrender) = evidence;
        let p = item.proposal();
        let now = chrono::Utc::now().timestamp_millis();
        let (poll, reply) = dispatch::journal(&self.db, self.pool, holder, item)?;
        let reply = reply.ok_or(Fault::Unavailable)?;
        let d = &reply.decision;
        if proof.body.ending != Outcome::NoStart
            || !surrender.gives_up(&p.policy.host, &poll.request, d, proof, now)
        {
            return Err(Fault::Conflict);
        }
        let receipt = self.verified_return(&poll.request, d, proof, now)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = decision::state(&tx, item)?;
        if !matches!(state, State::Released | State::Closed)
            || !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM bookings b JOIN holds h ON b.ticket=h.ticket
             WHERE b.ticket=?1 AND b.retired=1 AND b.receipt=?2 AND h.returned=?2 AND h.exit=?3)",
                params![
                    &p.reservation.ticket,
                    encode(&receipt)?,
                    encode(&receipt.exit)?
                ],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(Fault::Unavailable);
        }
        let raw = encode(evidence)?;
        if tx.execute(
            "UPDATE trial_intents SET settlement=?1 WHERE id=?2 AND poll=?3 AND decision=?4
            AND ((closed=0 AND settlement IS NULL) OR settlement=?1)",
            params![raw, item.id(), encode(&poll)?, encode(&reply)?],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok((poll, reply, evidence.clone()))
    }

    pub fn settle_surrender(
        &mut self,
        holder: Holder,
        item: &Intent,
        home: &Broker,
        key: &hearth_core::SecretKey,
    ) -> Result<()> {
        let (poll, reply, (proof, surrender)) = self.surrender_record(holder, item, None)?;
        if dispatch::lookup(&poll, home, key, item.proposal())?.as_ref() != Some(&reply) {
            return Err(Fault::Conflict);
        }
        home.reconcile_own(&proof, Some(&surrender))
            .map_err(|_| Fault::Unavailable)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !matches!(decision::state(&tx,item)?,State::Released|State::Closed)||
            tx.execute("UPDATE trial_intents SET closed=1 WHERE id=?1 AND poll=?2 AND decision=?3 AND settlement=?4",
               params![item.id(),encode(&poll)?,encode(&reply)?,encode(&(proof,surrender))?])?!=1{
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }
}
