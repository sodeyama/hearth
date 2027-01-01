use super::consent::{Permission, latest};
use super::*;
use hearth_client::managed::{ApprovedJob, OwnerPlan};

impl Broker {
    pub(super) fn check_owner_job(&self, db: &Connection, job: &ApprovedJob) -> Result<()> {
        self.provisioned(db, job.requester())?;
        let cfg = &self.config;
        let policy = &cfg.policy;
        let runtimes = [
            crate::MlxRuntime::reference(),
            crate::VllmRuntime::reference(),
        ];
        if job.shards() > policy.max_shards_per_job
            || !(policy.min_ncu_per_shard..=policy.max_ncu_per_shard).contains(&job.quote(None))
            || !job
                .workload()
                .runtimes
                .iter()
                .all(|r| cfg.approved_runtimes.contains(r) && runtimes.contains(r))
        {
            return Err(denied());
        }
        Ok(())
    }

    pub(super) fn check_offer(&self, db: &Connection, p: &Permission) -> Result<(Device, i64)> {
        self.check_offer_with_bid_error(db, p, denied)
    }

    pub(super) fn check_offer_with_bid_error(
        &self,
        db: &Connection,
        p: &Permission,
        invalid_history: fn() -> BrokerError,
    ) -> Result<(Device, i64)> {
        let (row, enrolled) = self.verify_binding(db, &p.policy.host)?;
        let o = &p.offer.body;
        let (live, created, withdrawn) = latest(db, &p.policy.host)?.ok_or_else(denied)?;
        if withdrawn
            || !scoped::order::after_bids(db, &p.policy.host, o).map_err(|e| match e {
                BrokerError::Unauthorized(_) => invalid_history(),
                other => other,
            })?
            || &live != p
            || o.issued < enrolled
            || o.stop_revision != row.stop_revision
            || row.stop_revision != row.closed_through
        {
            return Err(denied());
        }
        Ok((row, created))
    }

    pub fn enqueue_own(&self, plan: &OwnerPlan) -> Result<bool> {
        self.enqueue_at(plan, || chrono::Utc::now().timestamp_millis())
    }

    pub(super) fn enqueue_at(&self, plan: &OwnerPlan, clock: impl FnOnce() -> i64) -> Result<bool> {
        let job = plan.verified().ok_or_else(denied)?;
        let o = &plan.order.body;
        if o.is_isolated() {
            return Err(denied());
        }
        let approval = o.reference();
        self.transact(|db| {
            self.check_owner_job(db, &job)?;
            for offer in &plan.offers {
                if trial::dedicated(db, &offer.body.reference())? {
                    return Err(denied());
                }
            }
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM trial_admissions t
                 WHERE t.job=?1 AND (t.confirmed_order IS NOT NULL OR
                       NOT EXISTS(SELECT 1 FROM managed_jobs j WHERE j.job=t.job)))",
                [job.id()],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(denied());
            }
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM managed_orders WHERE reference=?1)",
                [&approval],
                |r| r.get::<_, bool>(0),
            )? {
                return Ok(false);
            }
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM trial_admissions
                WHERE member=?1 AND member_key=?2 AND order_id=?3)",
                params![o.provider.member, o.provider.key, o.id],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(denied());
            }
            self.install_job(db, plan, &job, clock)
        })
    }

    pub(super) fn install_job(
        &self,
        db: &Connection,
        plan: &OwnerPlan,
        job: &ApprovedJob,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        let o = &plan.order.body;
        let approval = o.reference();
        let mut required_time = o.issued;
        let mut policies = Vec::with_capacity(plan.offers.len());
        for offer in &plan.offers {
            let p = permission(db, &offer.body.reference())?;
            if p.offer != *offer || !p.policy.allows(job, o, offer) {
                return Err(denied());
            }
            required_time = required_time.max(self.check_offer(db, &p)?.1);
            policies.push(p.policy);
        }
        if !plan
            .order
            .permitted(&o.provider, job, &plan.offers, Some(&plan.salt), &policies)
        {
            return Err(denied());
        }
        let now = clock();
        if !(required_time..o.expires).contains(&now) {
            return Err(denied());
        }
        let lookup = "SELECT a.generation,a.reference,a.recorded_ms FROM managed_orders a
            JOIN managed_jobs j ON j.job=a.job WHERE a.job=?1 AND a.retired_ms IS NULL
            AND j.closed_ms IS NULL AND j.owner=?2 AND j.manifest=?3
            AND j.signature=?4 AND j.salt=?5";
        let existing = db
            .query_row(
                lookup,
                params![
                    job.id(),
                    o.provider.member,
                    plan.manifest,
                    plan.signature,
                    plan.salt
                ],
                |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        match existing {
            Some((last, prior, recorded))
                if last.checked_add(1) == Some(o.generation) && o.issued >= recorded =>
            {
                let retire = "UPDATE managed_orders SET retired_ms=?2
                    WHERE reference=?1 AND retired_ms IS NULL AND NOT EXISTS(
                        SELECT 1 FROM managed_attempts WHERE approval=?1 AND returned_ms IS NULL
                    ) AND NOT EXISTS(
                        SELECT 1 FROM managed_attempts m
                        WHERE m.approval=?1 AND (m.returned_ms>?2 OR NOT EXISTS(
                            SELECT 1 FROM managed_slots s WHERE s.slot=m.slot AND s.job=?3
                        ))
                    )";
                if db.execute(retire, params![prior, now, job.id()])? != 1 {
                    return Err(conflict("reconcile the previous order first"));
                }
            }
            None if o.generation == 1 => {
                let first =
                    "INSERT INTO managed_jobs(job,owner,manifest,signature,salt,registered_ms)
                    VALUES(?1,?2,?3,?4,?5,?6)";
                stored_one(db.execute(
                    first,
                    params![
                        job.id(),
                        o.provider.member,
                        plan.manifest,
                        plan.signature,
                        plan.salt,
                        now
                    ],
                )?)?;
                let mut insert =
                    db.prepare("INSERT INTO managed_slots(slot,job,shard) VALUES(?1,?2,?3)")?;
                for shard in 0..job.shards() {
                    stored_one(insert.execute(params![crate::random_id()?, job.id(), shard])?)?;
                }
            }
            _ => return Err(conflict("unexpected order generation")),
        }
        let raw = serde_json::to_vec(&plan.order).map_err(|_| denied())?;
        let add = "INSERT INTO managed_orders
            (reference,request,job,generation,signed,expires_ms,recorded_ms)
            VALUES(?1,?2,?3,?4,?5,?6,?7)";
        stored_one(db.execute(
            add,
            params![approval, o.id, job.id(), o.generation, raw, o.expires, now],
        )?)?;
        for (i, offer) in (0_u32..).zip(&o.offers) {
            stored_one(db.execute(
                "INSERT INTO managed_candidates(approval,ordinal,offer) VALUES(?1,?2,?3)",
                params![approval, i, offer],
            )?)?;
        }
        Ok(true)
    }
}

pub(super) fn permission(db: &Connection, reference: &str) -> Result<Permission> {
    let raw = db
        .query_row(
            "SELECT consent FROM managed_permissions WHERE offer=?1",
            [reference],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?
        .ok_or_else(denied)?;
    let p: Permission = serde_json::from_slice(&raw).map_err(|_| inconsistent())?;
    if p.offer.body.reference() != reference || !p.policy.binds(&p.offer) {
        return Err(inconsistent());
    }
    Ok(p)
}
