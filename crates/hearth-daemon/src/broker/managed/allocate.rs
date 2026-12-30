use super::*;
use super::{
    archive::{Archived, archive},
    consent::Permission,
    queue::permission,
};
use hearth_client::{
    api::MAX_OUTPUT_BYTES,
    managed::{Award, Grant, Permit, Request, Role, Task},
};
use hearth_core::RESULT_RULES;

impl Broker {
    pub(super) fn assign(&self, db: &Connection, r: &Request, now: i64) -> Result<Option<Award>> {
        let h = &r.hold.body;
        let pin = &h.host;
        let p = permission(db, &h.offer)?;
        if &p.policy.host != pin || h.issued < p.offer.body.issued {
            return Err(denied());
        }
        let (row, created) = self.check_offer(db, &p)?;
        if now < created
            || now >= p.offer.body.expires
            || !self.config.approved_runtimes.contains(&p.policy.runtime)
        {
            return Err(denied());
        }
        if !row.fresh(now / 1000)
            || store::active_leases_of(db, &pin.owner.member)?
                >= self.config.policy.max_leases_per_worker
            || db.query_row(
                "SELECT EXISTS(SELECT 1 FROM managed_attempts
                WHERE pool=?1 AND returned_ms IS NULL)
                OR EXISTS(SELECT 1 FROM scoped_bids
                WHERE (pool=?1 OR execution=?2) AND returned_ms IS NULL)",
                params![pin.pool, pin.device.execution],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(None);
        }
        let Some(order) = self.candidate(db, &p, h.memory_gib, now)? else {
            return Ok(None);
        };
        let award = self.issue(db, r, &order, now)?;
        retain(db, &p, &award)?;
        Ok(Some(award))
    }

    fn candidate(
        &self,
        db: &Connection,
        p: &Permission,
        memory: u32,
        now: i64,
    ) -> Result<Option<Archived>> {
        let mut q = db.prepare(
            "SELECT a.reference FROM managed_candidates c
            JOIN managed_orders a ON a.reference=c.approval JOIN managed_jobs j ON j.job=a.job
            WHERE c.offer=?1 AND a.retired_ms IS NULL AND j.closed_ms IS NULL AND j.owner=?2
            AND a.recorded_ms<=?3 AND a.expires_ms>?3
            AND EXISTS(SELECT 1 FROM managed_slots s WHERE s.job=j.job AND s.state='open')
            ORDER BY j.seq",
        )?;
        let mut rows = q.query(params![
            p.offer.body.reference(),
            p.policy.host.owner.member,
            now
        ])?;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let entry = archive(db, &key)?;
            let order = &entry.plan.order.body;
            let count: u32 = db.query_row(
                "SELECT COUNT(*) FROM managed_attempts
                WHERE approval=?1 AND returned_ms IS NULL",
                [&key],
                |r| r.get(0),
            )?;
            if count >= order.limit
                || memory < entry.job.memory_gb()
                || !p.policy.allows(&entry.job, order, &p.offer)
            {
                continue;
            }
            match self.check_owner_job(db, &entry.job) {
                Ok(()) => return Ok(Some(entry)),
                Err(BrokerError::Unauthorized(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    fn issue(&self, db: &Connection, r: &Request, entry: &Archived, now: i64) -> Result<Award> {
        let k = self.control_key.as_ref().ok_or_else(denied)?;
        let order = &entry.plan.order.body;
        let job = &entry.job;
        let h = &r.hold.body;
        let slot_sql = "SELECT slot,shard,attempt FROM managed_slots
            WHERE job=?1 AND state='open' ORDER BY shard LIMIT 1";
        let (slot, shard, last) = db.query_row(slot_sql, [job.id()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, u32>(2)?))
        })?;
        let items = job.items(shard).ok_or_else(denied)?;
        let task = Task {
            job: job.id().into(),
            manifest: job.digest().into(),
            shard,
            role: Role::Generate,
            slot,
            start: items.start,
            end: items.end,
            runtime: order.runtime_for(&h.offer).ok_or_else(denied)?.to_owned(),
            dataset: job.workload().dataset_sha256.clone(),
            model: job.model().into(),
            max_output_bytes: self.config.policy.max_output_bytes.min(MAX_OUTPUT_BYTES) as u32,
            rules: RESULT_RULES,
            audit: "likelihood".into(),
            pricing: 1,
            quote: job.quote(None),
            writer_output: String::new(),
            sample: vec![],
        };
        let cap = now.saturating_add(i64::from(self.config.policy.lease_secs) * 1000);
        let expires = order.expires.min(h.expires).min(cap);
        let grant = Grant {
            order: order.reference(),
            offer: h.offer.clone(),
            lease: crate::random_id()?,
            shard,
            attempt: last.checked_add(1).ok_or_else(denied)?,
            task: task.digest().ok_or_else(denied)?,
            reservation: h.reservation.clone(),
            issued: now,
            expires,
        }
        .sign(k)
        .map_err(|_| denied())?;
        let permit = Permit {
            grant: grant.body.reference(),
            sequence: 1,
            predecessor: grant.body.reference(),
            issued: now,
            expires: expires.min(now.saturating_add(60_000)),
        }
        .sign(k)
        .map_err(|_| denied())?;
        let award = Award {
            task,
            grant,
            permit,
        };
        if award
            .assignment(job, &entry.plan)
            .selected(&h.host.owner)
            .is_none_or(|o| o.reference() != h.offer)
        {
            return Err(denied());
        }
        Ok(award)
    }
}

fn retain(db: &Connection, p: &Permission, award: &Award) -> Result<()> {
    let h = &p.policy.host;
    let g = &award.grant.body;
    let task = &award.task;
    let bytes = serde_json::to_vec(award).map_err(|_| denied())?;
    let claim = "UPDATE managed_slots SET state='held',attempt=?4 WHERE slot=?1 AND job=?2
             AND shard=?3 AND attempt+1=?4 AND state='open'";
    if db.execute(claim, params![task.slot, task.job, task.shard, g.attempt])? != 1 {
        return Err(conflict("slot is unavailable"));
    }
    let sql="INSERT INTO managed_attempts(lease,slot,attempt,owner,approval,execution,pool,reservation,
            reference,assignment,expires_ms,state) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'held')";
    db.execute(
        sql,
        params![
            g.lease,
            task.slot,
            g.attempt,
            h.owner.member,
            g.order,
            h.device.execution,
            h.pool,
            g.reservation,
            g.reference(),
            bytes,
            g.expires
        ],
    )?;
    Ok(())
}
