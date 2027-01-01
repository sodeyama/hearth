use super::*;
use super::{archive::archive, dispatch::replay, queue::permission};
use hearth_client::managed::{Award, Disposition, OwnerPlan, Policy, Request};

impl Broker {
    pub fn with_launch_authority<T>(
        &self,
        plan: &OwnerPlan,
        policy: &Policy,
        r: &Request,
        value: &Disposition,
        launch: impl FnOnce() -> T,
    ) -> Result<T> {
        value.verify_own(plan, policy, r).ok_or_else(denied)?;
        let mut db = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        self.live(&tx, plan, policy, r, value, || {
            chrono::Utc::now().timestamp_millis()
        })?;
        let outcome = launch();
        drop(tx);
        Ok(outcome)
    }

    pub fn current_assignment(
        &self,
        plan: &OwnerPlan,
        policy: &Policy,
        r: &Request,
        value: &Disposition,
    ) -> Result<Device> {
        self.current_at(plan, policy, r, value, || {
            chrono::Utc::now().timestamp_millis()
        })
    }

    pub(super) fn current_at(
        &self,
        plan: &OwnerPlan,
        policy: &Policy,
        r: &Request,
        value: &Disposition,
        clock: impl FnOnce() -> i64,
    ) -> Result<Device> {
        value.verify_own(plan, policy, r).ok_or_else(denied)?;
        self.transact(|db| self.live(db, plan, policy, r, value, clock))
    }

    pub(super) fn live(
        &self,
        db: &Connection,
        plan: &OwnerPlan,
        policy: &Policy,
        r: &Request,
        value: &Disposition,
        clock: impl FnOnce() -> i64,
    ) -> Result<Device> {
        let award = value.award.as_ref().ok_or_else(denied)?;
        let g = &award.grant.body;
        let who = &policy.host.owner;
        if plan.order.body.is_isolated() {
            return Err(denied());
        }
        let entry = archive(db, &g.order)?;
        self.check_owner_job(db, &entry.job)?;
        if &entry.plan != plan || replay(db, r)?.as_ref() != Some(value) {
            return Err(denied());
        }
        let selected = permission(db, &g.offer)?;
        let (device, created) = self.check_offer(db, &selected)?;
        if &selected.policy != policy
            || !is_held(db, &policy.host, award)?
            || !latest_fence(db, r)?
            || store::active_leases_of(db, &who.member)? > self.config.policy.max_leases_per_worker
            || (award.task.max_output_bytes as usize) > self.config.policy.max_output_bytes
            || g.expires - g.issued > i64::from(self.config.policy.lease_secs) * 1000
        {
            return Err(denied());
        }
        let now = clock();
        if created > g.issued
            || !(g.issued..award.permit.body.expires).contains(&now)
            || !device.fresh(now / 1000)
        {
            return Err(denied());
        }
        Ok(device)
    }
}

pub(super) fn latest_fence(db: &Connection, r: &Request) -> Result<bool> {
    let h = &r.hold.body;
    let latest=db.query_row("SELECT epoch,reservation FROM managed_fences WHERE pool=?1 ORDER BY epoch DESC LIMIT 1",
        [&h.host.pool],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?))).optional()?;
    Ok(latest.is_some_and(|(epoch, reservation)| epoch == h.epoch && reservation == h.reservation))
}

pub(super) fn is_held(db: &Connection, pin: &Host, a: &Award) -> Result<bool> {
    let g = &a.grant.body;
    let bytes = serde_json::to_vec(a).map_err(|_| denied())?;
    let sql = "SELECT EXISTS(
        SELECT 1 FROM managed_attempts m
        JOIN managed_slots s ON m.slot=s.slot AND m.attempt=s.attempt
        JOIN managed_orders o ON m.approval=o.reference AND o.job=s.job
        JOIN managed_jobs j ON j.job=s.job AND j.owner=m.owner
        WHERE m.lease=?1 AND m.reference=?2 AND m.assignment=?3
        AND m.state='held' AND m.returned_ms IS NULL AND m.reservation=?4
        AND m.execution=?5 AND m.pool=?6 AND m.owner=?7
        AND m.expires_ms=?8 AND m.attempt=?9 AND s.slot=?10
        AND s.job=?11 AND s.shard=?12 AND s.state='held'
        AND o.reference=?13 AND o.retired_ms IS NULL AND j.closed_ms IS NULL
    )";
    Ok(db.query_row(
        sql,
        params![
            g.lease,
            g.reference(),
            bytes,
            g.reservation,
            pin.device.execution,
            pin.pool,
            pin.owner.member,
            g.expires,
            g.attempt,
            a.task.slot,
            a.task.job,
            g.shard,
            g.order
        ],
        |r| r.get(0),
    )?)
}
