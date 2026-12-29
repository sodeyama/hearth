use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StartReport {
    pub claim: Signed<Event>,
    pub started: Signed<Event>,
}

impl WritingProof {
    pub fn start(&self) -> StartReport {
        StartReport {
            claim: self.events[0].clone(),
            started: self.events[1].clone(),
        }
    }
}

impl StartReport {
    pub fn verifies(&self, run: &OwnerRun<'_>, at: i64) -> bool {
        let Some(a) = run.reply.award.as_ref() else {
            return false;
        };
        if run
            .reply
            .verify_own(run.plan, run.policy, run.request)
            .is_none()
        {
            return false;
        }
        let grant = a.grant.body.reference();
        let permit = &a.permit.body;
        let initial = &self.claim.body;
        let next = &self.started.body;
        let policy = run.policy;
        initial.kind == Kind::Claim
            && initial.sequence == 1
            && initial.previous == grant
            && next.kind == Kind::Started
            && next.sequence == 2
            && next.previous == initial.reference()
            && initial.observed <= next.observed
            && next.observed <= at
            && [&self.claim, &self.started].iter().all(|signed| {
                let e = &signed.body;
                e.valid()
                    && signed.authentic(&policy.host.device.execution)
                    && e.grant == grant
                    && e.permit == permit.reference()
                    && (permit.issued..permit.expires).contains(&e.observed)
                    && e.local_barrier == policy.local_barrier
                    && e.stop_revision == policy.stop_revision
            })
    }
}
