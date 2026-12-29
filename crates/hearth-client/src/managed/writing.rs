use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WritingProof {
    pub events: [Signed<Event>; 4],
    pub delivery: Signed<Delivery>,
    pub handback: Signed<Handback>,
}

impl WritingProof {
    pub fn reference(&self) -> String {
        let p = SigningPayload::new("hearth/managed/returned-delivery/v1")
            .field(self.delivery.body.reference())
            .field(self.handback.body.reference());
        sha256_hex(p.as_bytes())
    }
}

pub struct OwnerRun<'a> {
    pub plan: &'a OwnerPlan,
    pub policy: &'a Policy,
    pub request: &'a Request,
    pub reply: &'a Disposition,
}

impl OwnerRun<'_> {
    pub fn checked(&self, proof: &WritingProof, result: &CheckedResult, now: i64) -> bool {
        let Some(job) = self.reply.verify_own(self.plan, self.policy, self.request) else {
            return false;
        };
        let Some(a) = self.reply.award.as_ref() else {
            return false;
        };
        let h = &proof.handback.body;
        let pin = &self.policy.host;
        let finished = proof.events[2].body.observed;
        let released = proof.events[3].body.observed;
        let trace = Trace {
            events: &proof.events,
            delivery: &proof.delivery,
            applied: std::slice::from_ref(&a.permit),
        };
        h.ending == Ending::Finished
            && h.result == result.commitment().digest()
            && (finished..=released).contains(&h.observed)
            && proof.handback.returned(pin, self.request, self.reply, now)
            && trace.matches(&pin.owner, a.assignment(&job, self.plan), result, &[], now)
    }

    pub fn acknowledged(
        &self,
        proof: &WritingProof,
        result: &CheckedResult,
        receipt: &Signed<Accepted>,
    ) -> bool {
        let a = &receipt.body;
        let d = &proof.delivery;
        a.valid()
            && receipt.authentic(&self.policy.host.owner.guild.key)
            && a.delivery == proof.reference()
            && a.grant == d.body.grant
            && a.permit == d.body.permit
            && self.checked(proof, result, a.accepted)
    }
}
