mod retry;
use super::*;
use hearth_client::{
    document::Signed,
    managed::{
        Accepted, CheckedResult, Disposition, OwnerPlan, OwnerRun, Policy, Request, WritingProof,
    },
};
use hearth_core::ShardOutput;
pub use retry::DeliveryRetry;

const OUTBOX: &str = "
CREATE TABLE IF NOT EXISTS stop_outbox (
    barrier TEXT PRIMARY KEY CHECK(length(barrier)=64),
    execution TEXT NOT NULL,
    host TEXT NOT NULL,
    record TEXT NOT NULL UNIQUE CHECK(length(CAST(record AS BLOB)) BETWEEN 1 AND 65536),
    turns INTEGER NOT NULL CHECK(turns>0),
    sent INTEGER NOT NULL DEFAULT 0 CHECK(sent IN (0,1))
) STRICT;
CREATE INDEX IF NOT EXISTS pending_stop_returns ON stop_outbox(execution,turns) WHERE sent=0;
CREATE TABLE IF NOT EXISTS writing_outbox (
    grant_ref TEXT PRIMARY KEY,
    context TEXT NOT NULL,
    evidence TEXT NOT NULL UNIQUE,
    payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 67108864),
    metrics TEXT NOT NULL,
    receipt TEXT UNIQUE
) STRICT;";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Context {
    plan: OwnerPlan,
    policy: Policy,
    request: Request,
    reply: Disposition,
}

impl Context {
    fn run(&self) -> OwnerRun<'_> {
        OwnerRun {
            plan: &self.plan,
            policy: &self.policy,
            request: &self.request,
            reply: &self.reply,
        }
    }
}

pub struct Pending {
    context: Context,
    pub proof: WritingProof,
    pub output: ShardOutput,
}

fn matches(run: &OwnerRun<'_>, result: &CheckedResult, output: &ShardOutput) -> bool {
    let Some(a) = &run.reply.award else {
        return false;
    };
    if output.metrics.len() > 64 || output.metrics.keys().any(|k| k.len() > 128) {
        return false;
    }
    let fields: Vec<_> = output
        .metrics
        .iter()
        .map(|(k, &v)| (k.as_str(), v))
        .collect();
    a.task.result(&output.bytes, &fields, &[]).as_ref() == Some(result.commitment())
}

impl Book {
    pub(super) fn open_outbox(db: &Connection) -> Result<()> {
        db.execute_batch(OUTBOX)?;
        Ok(())
    }

    pub fn stage(
        &mut self,
        run: &OwnerRun<'_>,
        proof: &WritingProof,
        output: &ShardOutput,
        result: &CheckedResult,
        now: i64,
    ) -> Result<bool> {
        self.verified_return(run.request, run.reply, &proof.handback, now)?;
        if !run.checked(proof, result, now) || !matches(run, result, output) {
            return Err(Fault::InvalidResponse);
        }
        let grant = &proof.delivery.body.grant;
        let evidence = encode(proof)?;
        let metrics = encode(&output.metrics)?;
        let context = encode(&Context {
            plan: run.plan.clone(),
            policy: run.policy.clone(),
            request: run.request.clone(),
            reply: run.reply.clone(),
        })?;
        let args = params![grant, evidence, output.bytes, metrics, context];
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let insert = "INSERT INTO writing_outbox(grant_ref,evidence,payload,metrics,context)
            VALUES(?1,?2,?3,?4,?5) ON CONFLICT DO NOTHING";
        let n = tx.execute(insert, args)?;
        let identical = "SELECT EXISTS(SELECT 1 FROM writing_outbox
            WHERE grant_ref=?1 AND evidence=?2 AND payload=?3 AND metrics=?4 AND context=?5)";
        if n == 0 && !tx.query_row(identical, args, |r| r.get::<_, bool>(0))? {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(n == 1)
    }

    pub fn awaiting_ack(&self) -> Result<Vec<String>> {
        let sql = "SELECT grant_ref FROM writing_outbox WHERE receipt IS NULL ORDER BY rowid";
        let mut q = self.db.prepare(sql)?;
        Ok(q.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn pending_writing(&self, grant: &str) -> Result<Option<Pending>> {
        let sql = "SELECT evidence,payload,metrics,context FROM writing_outbox
            WHERE grant_ref=?1 AND receipt IS NULL";
        let row = self
            .db
            .query_row(sql, [grant], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .optional()?;
        let Some((raw, bytes, metrics, context)) = row else {
            return Ok(None);
        };
        let proof = decode::<WritingProof>(&raw)?;
        if proof.delivery.body.grant != grant {
            return Err(Fault::Conflict);
        }
        let context: Context = decode(&context)?;
        let run = context.run();
        let output = ShardOutput {
            bytes,
            metrics: decode(&metrics)?,
        };
        if !run.recorded(&proof, &output, None) {
            return Err(Fault::InvalidResponse);
        }
        self.verified_return(
            run.request,
            run.reply,
            &proof.handback,
            proof.delivery.body.issued,
        )?;
        Ok(Some(Pending {
            proof,
            context,
            output,
        }))
    }

    pub fn acknowledge(&mut self, pending: &Pending, receipt: &Signed<Accepted>) -> Result<bool> {
        let p = &pending.proof;
        let run = &pending.context.run();
        if !run.recorded(p, &pending.output, Some(receipt)) {
            return Err(Fault::InvalidResponse);
        }
        self.verified_return(run.request, run.reply, &p.handback, receipt.body.accepted)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let args = params![
            receipt.body.grant,
            encode(p)?,
            pending.output.bytes,
            encode(&pending.output.metrics)?,
            encode(receipt)?,
            encode(&pending.context)?
        ];
        let update = "UPDATE writing_outbox SET receipt=?5 WHERE grant_ref=?1
            AND evidence=?2 AND payload=?3 AND metrics=?4 AND context=?6 AND receipt IS NULL";
        let n = tx.execute(update, args)?;
        let same = "SELECT EXISTS(SELECT 1 FROM writing_outbox WHERE grant_ref=?1
            AND evidence=?2 AND payload=?3 AND metrics=?4 AND context=?6 AND receipt=?5)";
        if n == 0 && !tx.query_row(same, args, |r| r.get::<_, bool>(0))? {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(n == 1)
    }
}
