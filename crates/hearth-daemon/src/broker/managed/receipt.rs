use super::*;
use super::{attempt::Attempt, live::is_held};
use hearth_client::{
    api::MAX_OUTPUT_BYTES,
    document::Signed,
    managed::{Accepted, CheckedResult, WritingProof},
};
use hearth_core::ShardOutput;

struct Submission<'a> {
    proof: &'a WritingProof,
    output: &'a ShardOutput,
    evidence: Vec<u8>,
    metrics: Vec<u8>,
}

impl<'a> Submission<'a> {
    fn new(proof: &'a WritingProof, output: &'a ShardOutput) -> Result<Self> {
        if output.bytes.is_empty()
            || output.bytes.len() > MAX_OUTPUT_BYTES
            || output.metrics.len() > 64
            || output
                .metrics
                .iter()
                .any(|(k, n)| k.len() > 128 || !n.is_finite())
        {
            return Err(denied());
        }
        let evidence = serde_json::to_vec(proof).map_err(|_| denied())?;
        let metrics = serde_json::to_vec(&output.metrics).map_err(|_| denied())?;
        if evidence.len() > 131072 || metrics.len() > 16384 {
            return Err(denied());
        }
        Ok(Self {
            proof,
            output,
            evidence,
            metrics,
        })
    }

    fn replay(&self, db: &Connection, controller: &str) -> Result<Option<Signed<Accepted>>> {
        let d = &self.proof.delivery.body;
        let reference = self.proof.reference();
        let sql = "SELECT receipt,accepted_ms,proof=?2 AND output=?3 AND metrics=?4
            FROM managed_receipts WHERE delivery=?1";
        let args = params![reference, self.evidence, self.output.bytes, self.metrics];
        let previous = db
            .query_row(sql, args, |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })
            .optional()?;
        let Some((saved, at, same)) = previous else {
            return Ok(None);
        };
        let ack: Signed<Accepted> = serde_json::from_slice(&saved).map_err(|_| denied())?;
        if !same
            || !ack.authentic(controller)
            || ack.body.accepted != at
            || ack.body.grant != d.grant
            || ack.body.permit != d.permit
            || ack.body.delivery != reference
            || !Attempt::read(db, &d.grant)?
                .run()
                .recorded(self.proof, self.output, Some(&ack))
        {
            return Err(denied());
        }
        Ok(Some(ack))
    }
}

impl Broker {
    pub async fn accept_writing(
        &self,
        proof: &WritingProof,
        output: &ShardOutput,
    ) -> Result<Signed<Accepted>> {
        self.accept_at(proof, output, || chrono::Utc::now().timestamp_millis())
            .await
    }

    pub(super) async fn accept_at(
        &self,
        proof: &WritingProof,
        output: &ShardOutput,
        mut clock: impl FnMut() -> i64,
    ) -> Result<Signed<Accepted>> {
        let input = Submission::new(proof, output)?;
        let controller = self.control_key.as_ref().ok_or_else(denied)?.public_key();
        use std::ops::ControlFlow::{Break, Continue};
        let reference = &proof.delivery.body.grant;
        let first = self.transact(|db| {
            if let Some(old) = input.replay(db, &controller)? {
                return Ok(Break(old));
            }
            let a = Attempt::read(db, reference)?;
            let pin = &a.permission.policy.host;
            let now = clock();
            if !proof.delivery.authentic(&pin.device.execution)
                || !proof.handback.returned(pin, &a.request, &a.decision, now)
                || proof.delivery.body.issued > now
                || now >= a.award()?.permit.body.expires
            {
                return Err(denied());
            }
            self.eligible_result(db, &a)?;
            Ok(Continue(a))
        })?;
        let a = match first {
            Break(old) => return Ok(old),
            Continue(a) => a,
        };
        let job = &a.entry.job;
        let task = &a.award()?.task;
        let w = job.workload();
        let answers = if let Some(rule) = w.verifier.clone() {
            let _turn = self.downloading.lock().await;
            self.inputs
                .dataset_items(w, task.start..task.end, move |item| {
                    rule.expected_answer(item).map_err(|e| e.to_string())
                })
                .await?
        } else {
            Vec::new()
        };
        let checked = job
            .check_writing(task, output, &answers)
            .ok_or_else(denied)?;
        self.transact(|db| {
            if let Some(old) = input.replay(db, &controller)? {
                return Ok(old);
            }
            self.store_receipt(db, &a, &input, &checked, clock)
        })
    }

    fn eligible_result(&self, db: &Connection, a: &Attempt) -> Result<()> {
        if a.entry.plan.order.body.is_isolated() {
            return Err(denied());
        }
        self.check_owner_job(db, &a.entry.job)?;
        let p = &a.permission;
        let (_, created) = self.check_offer(db, p)?;
        let award = a.award()?;
        if created > award.grant.body.issued
            || !is_held(db, &p.policy.host, award)?
            || (award.task.max_output_bytes as usize) > self.config.policy.max_output_bytes
        {
            return Err(denied());
        }
        Ok(())
    }

    fn store_receipt(
        &self,
        db: &Connection,
        a: &Attempt,
        input: &Submission<'_>,
        checked: &CheckedResult,
        mut clock: impl FnMut() -> i64,
    ) -> Result<Signed<Accepted>> {
        let controller = self.control_key.as_ref().ok_or_else(denied)?;
        let proof = input.proof;
        self.eligible_result(db, a)?;
        let at = clock();
        if !a.run().checked(proof, checked, at) {
            return Err(denied());
        }
        super::start::remember(db, a, &proof.start(), at)?;
        let draw = checked.draw(|| (self.dice)().ok()).ok_or_else(denied)?;
        let d = &proof.delivery.body;
        let ack = Accepted {
            grant: d.grant.clone(),
            permit: d.permit.clone(),
            delivery: proof.reference(),
            accepted: at,
        }
        .sign(controller)
        .map_err(|_| denied())?;
        let award = a.award()?;
        let lease = &award.grant.body.lease;
        let slot = &award.task.slot;
        let raw = serde_json::to_vec(&ack).map_err(|_| denied())?;
        let sample = serde_json::to_vec(draw.places()).map_err(|_| denied())?;
        let seal = serde_json::to_vec(&proof.handback).map_err(|_| denied())?;
        let sql="INSERT INTO managed_receipts(slot,lease,delivery,accepted_ms,proof,receipt,output,metrics,draw)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)";
        db.execute(
            sql,
            params![
                slot,
                lease,
                ack.body.delivery,
                at,
                input.evidence,
                raw,
                input.output.bytes,
                input.metrics,
                sample
            ],
        )?;
        let accept = "UPDATE managed_attempts SET state='accepted',returned_ms=?2,release=?3
            WHERE lease=?1 AND returned_ms IS NULL AND state='held'";
        let finish = "UPDATE managed_slots SET state='accepted' WHERE slot=?1 AND state='held'";
        if db.execute(accept, params![lease, at, seal])? != 1 || db.execute(finish, [slot])? != 1 {
            return Err(conflict("result already resolved"));
        }
        let end = clock();
        if !(at..award.permit.body.expires).contains(&end) {
            return Err(denied());
        }
        Ok(ack)
    }
}
