use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerPlan {
    pub manifest: String,
    pub signature: String,
    pub salt: String,
    pub order: Signed<Order>,
    pub offers: Vec<Signed<Offer>>,
}

impl OwnerPlan {
    pub fn verified(&self) -> Option<ApprovedJob> {
        let role = &self.order.body;
        let job = ApprovedJob::verify(&self.manifest, &self.signature, &role.requester)?;
        (role.role == Role::Generate
            && self
                .order
                .approved_for(&role.provider, &job, &self.offers, Some(&self.salt)))
        .then_some(job)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Award {
    pub grant: Signed<Grant>,
    pub permit: Signed<Permit>,
    pub task: Task,
}

impl Award {
    pub fn assignment<'a>(&'a self, job: &'a ApprovedJob, plan: &'a OwnerPlan) -> Assignment<'a> {
        Assignment {
            job,
            basis: Basis::Generation(&plan.salt),
            order: &plan.order,
            offers: &plan.offers,
            grant: &self.grant,
            task: &self.task,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disposition {
    pub answer: Signed<Allocation>,
    pub award: Option<Award>,
}

impl Disposition {
    pub fn authentic(&self, pin: &Host, request: &Request) -> bool {
        let work = self.award.as_ref().map(|a| (&a.grant, &a.permit));
        self.answer.answers(pin, request, work)
            && self.award.as_ref().is_none_or(|a| {
                a.task.digest().as_ref() == Some(&a.grant.body.task)
                    && a.task.shard == a.grant.body.shard
                    && a.task.role == Role::Generate
            })
    }

    pub fn verify_own(
        &self,
        plan: &OwnerPlan,
        policy: &Policy,
        request: &Request,
    ) -> Option<ApprovedJob> {
        let job = plan.verified()?;
        let host = &policy.host;
        let award = self.award.as_ref()?;
        if !self.authentic(host, request)
            || !policy.allows(&job, &plan.order.body)
            || job.memory_gb() > request.hold.body.memory_gib
        {
            return None;
        }
        let selected = award.assignment(&job, plan).selected(&host.owner)?;
        let signed = plan.offers.iter().find(|o| &o.body == selected)?;
        (selected.issued <= request.hold.body.issued && policy.binds(signed)).then_some(job)
    }
}
