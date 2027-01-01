use super::*;
use super::{
    archive::{Archived, archive},
    consent::Permission,
    queue::permission,
};
use hearth_client::managed::{Award, Disposition, OwnerPlan, OwnerRun, Request};

pub(super) struct Attempt {
    pub entry: Archived,
    pub permission: Permission,
    pub request: Request,
    pub decision: Disposition,
}

impl Attempt {
    pub fn award(&self) -> Result<&Award> {
        self.decision.award.as_ref().ok_or_else(denied)
    }

    pub fn run(&self) -> OwnerRun<'_> {
        OwnerRun {
            plan: &self.entry.plan,
            policy: &self.permission.policy,
            request: &self.request,
            reply: &self.decision,
        }
    }

    pub(super) fn check_saved_assignment(&self, db: &Connection) -> Result<()> {
        let reference = self.award()?.grant.body.reference();
        match Self::read(db, &reference) {
            Ok(a) if a.request == self.request && a.decision == self.decision => Ok(()),
            Err(e @ BrokerError::Storage(_)) => Err(e),
            _ => Err(inconsistent()),
        }
    }

    pub fn read(db: &Connection, reference: &str) -> Result<Self> {
        let sql = "SELECT p.evidence,p.disposition FROM managed_polls p
            JOIN managed_attempts m ON m.lease=p.lease AND p.execution=m.execution
            WHERE m.reference=?1";
        let (evidence, body) = db
            .query_row(sql, [reference], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .optional()?
            .ok_or_else(denied)?;
        let request: Request = serde_json::from_slice(&evidence).map_err(|_| denied())?;
        let decision: Disposition = serde_json::from_slice(&body).map_err(|_| denied())?;
        let a = decision.award.as_ref().ok_or_else(denied)?;
        let g = &a.grant.body;
        let entry = archive(db, &g.order)?;
        let permission = permission(db, &g.offer)?;
        let p = &permission.policy;
        let pin = &p.host;
        let valid = if entry.plan.order.body.is_isolated() {
            trial::allocation::recorded_attempt(db, &request, &decision)?
        } else {
            decision.verify_own(&entry.plan, p, &request).is_some()
        };
        if g.reference() != reference || !valid {
            return Err(denied());
        }
        let sql = "SELECT EXISTS(
            SELECT 1 FROM managed_attempts m JOIN managed_slots s ON s.slot=m.slot
            JOIN managed_polls p ON p.lease=m.lease
            WHERE m.reference=?1 AND m.lease=?2 AND m.slot=?3 AND m.attempt=?4 AND m.owner=?5
            AND m.approval=?6 AND m.execution=?7 AND m.pool=?8 AND m.reservation=?9
            AND m.assignment=?10 AND m.expires_ms=?11 AND s.job=?12 AND s.shard=?13
            AND p.request=?14 AND p.reference=?15
        )";
        let bytes = serde_json::to_vec(a).map_err(|_| denied())?;
        let args = params![
            reference,
            g.lease,
            a.task.slot,
            g.attempt,
            pin.owner.member,
            g.order,
            pin.device.execution,
            pin.pool,
            g.reservation,
            bytes,
            g.expires,
            a.task.job,
            g.shard,
            request.poll.body.id,
            request.poll.body.reference()
        ];
        if !db.query_row(sql, args, |r| r.get::<_, bool>(0))? {
            return Err(denied());
        }
        Ok(Self {
            entry,
            permission,
            request,
            decision,
        })
    }
}

impl Broker {
    pub fn owner_attempt(
        &self,
        owner: &Account,
        reference: &str,
    ) -> Result<(OwnerPlan, Request, Disposition)> {
        self.transact(|db| {
            self.provisioned(db, owner)?;
            let a = Attempt::read(db, reference)?;
            if a.entry.plan.order.body.is_isolated() {
                return Err(denied());
            }
            let view = a.run();
            if &view.policy.host.owner != owner || !a.entry.job.covers(&a.award()?.task) {
                return Err(denied());
            }
            Ok((a.entry.plan, a.request, a.decision))
        })
    }
}
