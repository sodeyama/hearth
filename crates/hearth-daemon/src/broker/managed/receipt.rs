mod draw;
pub(super) use draw::Selection;

use super::*;
use super::{attempt::Attempt, live::is_held};
use hearth_client::{
    api::MAX_OUTPUT_BYTES,
    document::Signed,
    managed::{Accepted, CheckedResult, WritingProof},
};
use hearth_core::{GenerationParams, ShardOutput, most_to_score};

pub(super) fn max_draw_bytes() -> u32 {
    1 + 11 * most_to_score(u32::MAX)
}

#[derive(PartialEq, Eq)]
struct Saved {
    receipt: Vec<u8>,
    accepted: i64,
    draw: Selection,
    start: Option<i64>,
    expired: bool,
}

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

    fn saved(&self, db: &Connection) -> Result<Option<Saved>> {
        let prefix = self.proof.start();
        let sql = "SELECT r.receipt,r.accepted_ms,
            CASE WHEN length(r.draw) <= ?9 THEN r.draw END AS draw,p.recorded_ms,
            r.proof=?2 AND r.output=?3 AND r.metrics=?4,
            w.slot IS NOT NULL AND m.reference=?5 AND m.returned_ms=r.accepted_ms AND m.release=?6
                AND m.state='accepted' AND s.state='accepted'
                AND (p.lease IS NULL OR (p.started_ms=?7 AND p.events=?8
                     AND p.recorded_ms BETWEEN p.started_ms AND r.accepted_ms)),
            COALESCE(w.hours,0) AS hours,COALESCE(w.expired,0),w.draw_signature,w.legacy_draw
            FROM managed_receipts r
            LEFT JOIN managed_audit_windows w ON w.slot=r.slot AND w.accepted_ms=r.accepted_ms
            LEFT JOIN managed_attempts m ON m.lease=r.lease AND m.slot=r.slot
            LEFT JOIN managed_slots s ON s.slot=m.slot AND s.attempt=m.attempt
            LEFT JOIN managed_starts p ON p.lease=m.lease
            WHERE r.delivery=?1";
        let args = params![
            self.proof.reference(),
            self.evidence,
            self.output.bytes,
            self.metrics,
            self.proof.delivery.body.grant,
            serde_json::to_vec(&self.proof.handback).map_err(|_| denied())?,
            prefix.started.body.observed,
            serde_json::to_vec(&prefix).map_err(|_| denied())?,
            max_draw_bytes(),
        ];
        let found = db
            .query_row(sql, args, |r| {
                let saved = Saved {
                    receipt: r.get(0)?,
                    accepted: r.get(1)?,
                    draw: Selection::read(r)?,
                    start: r.get(3)?,
                    expired: r.get(7)?,
                };
                Ok((saved, r.get::<_, bool>(4)?, r.get::<_, Option<bool>>(5)?))
            })
            .optional()?;
        match found {
            None => Ok(None),
            Some((_, false, _)) => Err(denied()),
            Some((saved, true, Some(true))) => Ok(Some(saved)),
            _ => Err(inconsistent()),
        }
    }

    fn replay(&self, db: &Connection, controller: &str) -> Result<Option<Signed<Accepted>>> {
        let Some(saved) = self.saved(db)? else {
            return Ok(None);
        };
        let d = &self.proof.delivery.body;
        let ack: Signed<Accepted> = serde_json::from_slice(&saved.receipt).map_err(|_| denied())?;
        if !ack.authentic(controller)
            || ack.body.accepted != saved.accepted
            || ack.body.grant != d.grant
            || ack.body.permit != d.permit
            || ack.body.delivery != self.proof.reference()
        {
            return Err(denied());
        }
        let attempt = Attempt::read(db, &d.grant)?;
        if !attempt.run().recorded(self.proof, self.output, Some(&ack)) {
            return Err(denied());
        }
        let params = GenerationParams::from_workload(attempt.entry.job.workload())
            .map_err(|_| inconsistent())?;
        let places = saved
            .draw
            .verify(controller, &attempt.award()?.task.slot, &ack.body)?;
        if !self.output.allows_audit_sample(params.max_tokens, &places) {
            return Err(inconsistent());
        }
        Ok(Some(ack))
    }
}

impl Broker {
    pub(in crate::broker) fn expire_managed_audits(db: &Connection, now: i64) -> Result<()> {
        db.execute(
            "UPDATE managed_audit_windows SET expired=1 WHERE expired=0 AND deadline_ms<=?1",
            [now],
        )?;
        let due = "SELECT EXISTS(SELECT 1 FROM managed_audit_windows
                   WHERE expired=0 AND deadline_ms<=?1)";
        if db.query_row(due, [now], |r| r.get::<_, bool>(0))? {
            return Err(inconsistent());
        }
        Ok(())
    }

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
        let start = super::start::remember(db, a, &proof.start(), at)?;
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
        let hours = self.config.policy.audit_window_hours;
        let selected = Selection::sign(controller, slot, &ack.body, hours, sample);
        stored_one(db.execute(
            "INSERT INTO managed_audit_windows(slot,accepted_ms,hours,expired,draw_signature)
             VALUES(?1,?2,?3,?4,?5)",
            params![slot, at, hours, hours == 0, selected.signature],
        )?)?;
        let sql="INSERT INTO managed_receipts(slot,lease,delivery,accepted_ms,proof,receipt,output,metrics,draw)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)";
        stored_one(db.execute(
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
                selected.sample
            ],
        )?)?;
        let accept = "UPDATE managed_attempts SET state='accepted',returned_ms=?2,release=?3
            WHERE lease=?1 AND returned_ms IS NULL AND state='held'";
        let finish = "UPDATE managed_slots SET state='accepted' WHERE slot=?1 AND state='held'";
        if db.execute(accept, params![lease, at, seal])? != 1 || db.execute(finish, [slot])? != 1 {
            return Err(conflict("result already resolved"));
        }
        let expected = Saved {
            receipt: raw,
            accepted: at,
            draw: selected,
            start: Some(start),
            expired: hours == 0,
        };
        let stored = input.saved(db)?.ok_or_else(inconsistent)?;
        if stored != expected {
            return Err(inconsistent());
        }
        stored
            .draw
            .verify(&controller.public_key(), slot, &ack.body)?;
        a.check_saved_assignment(db)?;
        let end = clock();
        if !(at..award.permit.body.expires).contains(&end) {
            return Err(denied());
        }
        Ok(ack)
    }
}
