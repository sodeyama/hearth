mod send;
use super::*;
use chrono::Utc;
use hearth_client::{
    document::{Record, Signed},
    managed::{Barrier, Disposition, Handback, Host, Kind, OwnerRun, Proof, Request},
};
use hearth_daemon::Broker;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frozen {
    barrier: Barrier,
    floor: u32,
    stopped: i64,
}

pub struct StopTarget(Frozen);

impl StopTarget {
    pub fn read(home: &Broker, host: &Host, id: &str) -> Result<Self> {
        let (barrier, floor, stopped) = home
            .managed_stop_barrier(host, id)
            .map_err(|_| Fault::Unavailable)?;
        if barrier.host != *host
            || barrier.request != id
            || barrier.attempt == 0
            || barrier.mode != Kind::Intake
            || stopped <= 0
            || barrier.digest().is_none()
        {
            return Err(Fault::InvalidResponse);
        }
        Ok(Self(Frozen {
            barrier,
            floor,
            stopped,
        }))
    }

    pub fn barrier(&self) -> &Barrier {
        &self.0.barrier
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Notice {
    stop: Frozen,
    poll: Request,
    decision: Disposition,
    receipt: Signed<Handback>,
    proof: Proof,
}

impl Notice {
    fn verify(&self, book: &Book, host: &Host, key: &str) -> Result<()> {
        let gate = &self.stop.barrier;
        let p = &self.proof;
        let report = &p.report.body;
        let h = &self.receipt.body;
        let award = self.decision.award.as_ref().ok_or(Fault::InvalidResponse)?;
        let now = Utc::now().timestamp_millis();
        if gate.host != *host
            || gate.mode != Kind::Intake
            || gate.digest().as_deref() != Some(key)
            || !p.pending_return(gate, self.stop.floor, self.stop.stopped, now)
            || &self.poll.hold.body.host != host
            || gate.attempt != award.grant.body.attempt
            || gate.grant != award.grant.body.reference()
            || gate.reservation != award.grant.body.reservation
            || report.exit != h.exit
            || report.handback != h.reference()
        {
            return Err(Fault::InvalidResponse);
        }
        book.verified_return(&self.poll, &self.decision, &self.receipt, report.observed)?;
        Ok(())
    }
}

impl Book {
    pub fn queue_stop_return(
        &self,
        gate: &impl Enforcer,
        run: &OwnerRun<'_>,
        target: &StopTarget,
        receipt: &Signed<Handback>,
        proof: &Proof,
    ) -> Result<bool> {
        let host = &run.policy.host;
        let stop = &target.0;
        let key = stop.barrier.digest().ok_or(Fault::InvalidResponse)?;
        let record = Notice {
            stop: stop.clone(),
            poll: run.request.clone(),
            decision: run.reply.clone(),
            receipt: receipt.clone(),
            proof: proof.clone(),
        };
        let raw = encode(&record)?;
        if raw.len() > 65536 {
            return Err(Fault::InvalidResponse);
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        self.match_stop_return(gate, run, &stop.barrier, stop.floor, receipt, &proof.report)?;
        record.verify(self, host, &key)?;
        let args = params![key, host.device.execution, raw, encode(host)?];
        let inserted = tx.execute(
            "INSERT INTO stop_outbox(barrier,execution,record,host,turns) VALUES(?1,?2,?3,?4,
            (SELECT IFNULL(MAX(turns),0)+1 FROM stop_outbox WHERE execution=?2 AND sent=0))
            ON CONFLICT(barrier) DO NOTHING",
            args,
        )?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM stop_outbox
            WHERE barrier=?1 AND execution=?2 AND record=?3 AND host=?4)",
            args,
            |q| q.get::<_, bool>(0),
        )? {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(inserted == 1)
    }
}
