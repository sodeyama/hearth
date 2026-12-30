use super::queue::permission;
use super::*;
use hearth_client::{
    document::Signed,
    managed::{ApprovedJob, Order, OwnerPlan},
};

pub(super) struct Archived {
    pub plan: OwnerPlan,
    pub job: ApprovedJob,
}

impl Broker {
    pub fn owner_plan(&self, owner: &Account, reference: &str) -> Result<OwnerPlan> {
        self.transact(|db| {
            self.provisioned(db, owner)?;
            let a = archive(db, reference)?;
            if a.job.requester() != owner {
                return Err(denied());
            }
            Ok(a.plan)
        })
    }
}

pub(super) fn archive(db: &Connection, reference: &str) -> Result<Archived> {
    let (job_id,owner,manifest,signature,salt,generation,signed,expires,recorded)=db.query_row(
        "SELECT j.job,j.owner,j.manifest,j.signature,j.salt,o.generation,o.signed,o.expires_ms,o.recorded_ms
         FROM managed_orders o JOIN managed_jobs j ON o.job=j.job WHERE o.reference=?1",
         [reference],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get(2)?,r.get(3)?,r.get(4)?,
         r.get::<_,u32>(5)?,r.get::<_,Vec<u8>>(6)?,r.get::<_,i64>(7)?,r.get::<_,i64>(8)?))
    ).optional()?.ok_or_else(denied)?;
    let order: Signed<Order> = serde_json::from_slice(&signed).map_err(|_| denied())?;
    let o = &order.body;
    if o.reference() != reference
        || o.job != job_id
        || o.provider.member != owner
        || o.generation != generation
        || o.expires != expires
        || !(o.issued..o.expires).contains(&recorded)
    {
        return Err(denied());
    }
    let mut q = db.prepare(
        "SELECT ordinal,offer FROM managed_candidates WHERE approval=?1 ORDER BY ordinal",
    )?;
    let mut rows = q.query([reference])?;
    let mut offers = Vec::new();
    let mut policies = Vec::new();
    while let Some(r) = rows.next()? {
        let i = r.get::<_, u32>(0)? as usize;
        let name: String = r.get(1)?;
        if i != offers.len() || o.offers.get(i) != Some(&name) {
            return Err(denied());
        }
        let p = permission(db, &name)?;
        offers.push(p.offer);
        policies.push(p.policy);
    }
    let plan = OwnerPlan {
        manifest,
        signature,
        salt,
        order,
        offers,
    };
    let job = plan.verified().ok_or_else(denied)?;
    if !plan.order.permitted(
        job.requester(),
        &job,
        &plan.offers,
        Some(&plan.salt),
        &policies,
    ) {
        return Err(denied());
    }
    Ok(Archived { plan, job })
}
