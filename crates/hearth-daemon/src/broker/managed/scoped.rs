mod archive;
mod artifact;
mod assess;
mod count;
mod fund;
mod held;
mod history;
mod import;
mod journal;
mod locks;
mod observe;
pub(super) mod order;
mod panel;
mod pick;
mod promise;
mod provider;
mod pull;
pub use pull::ScopedPull;
mod query;
mod rank;
mod receive;
mod refuse;
mod release;
mod risk;
mod screen;
mod wait;
mod window;
mod witness;
use super::*;
use chrono::Utc;
use hearth_client::{
    document::{Signed, decode},
    managed::ScopedJob,
    scoped::{Close, Submission},
};
use hearth_core::names::is_lower_hex;
pub use screen::ScopedOffer;

pub(super) fn stop_floor(db: &Connection, pin: &Host, now: i64) -> Result<u32> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM scoped_bids
        WHERE (pool=?1 OR execution=?2) AND returned_ms IS NULL)",
        params![pin.pool, pin.device.execution],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(denied());
    }
    let waiting = wait::latest(db, pin)?;
    if waiting.as_ref().is_some_and(|w| w.answer.body.issued > now) {
        return Err(denied());
    }
    let floor = waiting.map_or(0, |w| w.provision.offer.body.local_barrier);
    let last = db
        .query_row(
            "SELECT reference,returned_ms FROM scoped_bids WHERE execution=?1
        ORDER BY issued_ms DESC,rowid DESC LIMIT 1",
            [&pin.device.execution],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let Some((bid, at)) = last else {
        return Ok(floor);
    };
    let saved = provider::reservation(db, &bid, &pin.owner.guild.key)?;
    let end = saved.release.ok_or_else(denied)?;
    if &saved.provision.machine.body.host != pin || at > now || end.body.issued != at {
        return Err(denied());
    }
    Ok(floor.max(saved.provision.offer.body.local_barrier))
}
struct Saved {
    file: Submission,
    job: ScopedJob,
    at: i64,
    closed: Option<Signed<Close>>,
}

fn saved(db: &Connection, job: &str) -> Result<Option<Saved>> {
    if !is_lower_hex(job, 32) {
        return Err(denied());
    }
    let row=db.query_row(
        "SELECT owner,member_key,broker_key,manifest,approval,stage,request,recorded_ms,withdrawn,closed_ms
         FROM scoped_jobs WHERE job=?1",[job],|r|Ok((
             r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
             r.get::<_,String>(3)?,r.get::<_,Vec<u8>>(4)?,r.get::<_,Vec<u8>>(5)?,
             r.get::<_,String>(6)?,r.get::<_,i64>(7)?,r.get::<_,Option<Vec<u8>>>(8)?,
             r.get::<_,Option<i64>>(9)?))).optional()?;
    let Some((member, key, issuer, manifest, approval, stage, request, at, end, when)) = row else {
        return Ok(None);
    };
    let file = Submission {
        manifest,
        approval: decode(&approval).map_err(|_| denied())?,
        stage: decode(&stage).map_err(|_| denied())?,
    };
    let who = file.requester();
    if who.member != member
        || who.key != key
        || who.guild.key != issuer
        || file.stage.body.request != request
    {
        return Err(denied());
    }
    let work = file
        .verify(who, at)
        .filter(|j| j.id() == job)
        .ok_or_else(denied)?;
    let closed = match (end, when) {
        (None, None) => None,
        (Some(bytes), Some(stop)) => {
            let close: Signed<Close> = decode(&bytes).map_err(|_| denied())?;
            if !close.closes(&file, who, at, stop) {
                return Err(denied());
            }
            Some(close)
        }
        _ => return Err(denied()),
    };
    Ok(Some(Saved {
        file,
        job: work,
        at,
        closed,
    }))
}

impl Broker {
    fn check_staging(&self, db: &Connection, job: &ScopedJob) -> Result<()> {
        let d = job.draft();
        self.provisioned(db, &d.review.requester)?;
        let p = &self.config.policy;
        let installed = [
            crate::MlxRuntime::reference(),
            crate::VllmRuntime::reference(),
        ];
        if d.quote.shards > p.max_shards_per_job
            || !(p.min_ncu_per_shard..=p.max_ncu_per_shard).contains(&d.ncu_per_shard)
            || !d
                .workload
                .runtimes
                .iter()
                .all(|v| installed.contains(v) && self.config.approved_runtimes.contains(v))
        {
            return Err(denied());
        }
        Ok(())
    }

    pub fn stage_scoped(&self, caller: &Account, file: &Submission) -> Result<bool> {
        self.stage_at(caller, file, || Utc::now().timestamp_millis())
    }
    pub(super) fn stage_at(
        &self,
        caller: &Account,
        file: &Submission,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        if caller != file.requester() {
            return Err(denied());
        }
        self.transact(|db| {
            let now = clock();
            let job = file.verify(caller, now).ok_or_else(denied)?;
            self.check_staging(db, &job)?;
            if let Some(old) = saved(db, job.id())? {
                if old.at <= now && old.file == *file && old.closed.is_none() {
                    return Ok(false);
                }
                return Err(denied());
            }
            let s = &file.stage.body;
            let approval = serde_json::to_vec(&file.approval).map_err(|_| denied())?;
            let stage = serde_json::to_vec(&file.stage).map_err(|_| denied())?;
            if db.execute(
                "INSERT OR IGNORE INTO scoped_jobs
                (job,owner,member_key,broker_key,manifest,approval,stage,request,recorded_ms)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    job.id(),
                    caller.member,
                    caller.key,
                    caller.guild.key,
                    file.manifest,
                    approval,
                    stage,
                    s.request,
                    now
                ],
            )? != 1
            {
                return Err(denied());
            }
            for w in &job.draft().assignment.writers {
                db.execute(
                    "INSERT INTO scoped_writers(job,domain,broker_key,member,member_key)
                    VALUES(?1,?2,?3,?4,?5)",
                    params![job.id(), w.guild.domain, w.guild.key, w.member, w.key],
                )?;
            }
            Ok(true)
        })
    }
    pub fn close_scoped(&self, caller: &Account, close: &Signed<Close>) -> Result<bool> {
        self.close_scoped_at(caller, close, || Utc::now().timestamp_millis())
    }
    pub(super) fn close_scoped_at(
        &self,
        caller: &Account,
        close: &Signed<Close>,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.transact(|db|{
            self.provisioned(db,caller)?;
            if !close.authentic(&caller.key){return Err(denied());}
            let old=saved(db,&close.body.job)?.ok_or_else(denied)?;
            let now=clock();
            if !close.closes(&old.file,caller,old.at,now){return Err(denied());}
            if let Some(prior)=old.closed{
                if &prior==close{return Ok(false);}
                return Err(denied());
            }
            let bytes=serde_json::to_vec(close).map_err(|_|denied())?;
            if db.execute("UPDATE scoped_jobs SET withdrawn=?1,closed_ms=?2 WHERE job=?3 AND closed_ms IS NULL",
                params![bytes,now,old.job.id()])?!=1{return Err(denied());}
            Ok(true)
        })
    }
}
