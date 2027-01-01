use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dispatch {
    pub admission: String,
    pub order: String,
    pub job: String,
    pub intent: String,
    pub poll: String,
    pub minimum_ms: u64,
}

impl Record for Dispatch {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/trial/dispatch/v1")
            .field(&self.admission)
            .field(&self.order)
            .field(&self.job)
            .field(&self.intent)
            .field(&self.poll)
            .field(self.minimum_ms.to_be_bytes())
    }
}

impl Dispatch {
    fn valid_for(&self, request: &Request) -> bool {
        let c = self;
        let p = &request.poll.body;
        digest(&c.admission)
            && digest(&c.order)
            && id(&c.job)
            && id(&c.intent)
            && c.intent != p.id
            && c.poll == p.reference()
            && (1..Permit::MAX_SPAN_MS as u64).contains(&c.minimum_ms)
    }

    fn approved(
        &self,
        request: &Request,
        doc: &Admission,
        receipt: &Signed<Receipt>,
        policy: &Policy,
    ) -> bool {
        let h = &request.hold.body;
        let p = &request.poll.body;
        let c = self;
        let i = doc.intent();
        let Some(job) = doc.plan.verified() else {
            return false;
        };
        let Some(offer) = doc
            .plan
            .offers
            .iter()
            .find(|o| o.body.reference() == h.offer)
        else {
            return false;
        };
        self.valid_for(request)
            && request.current(&policy.host, p.issued)
            && self.fits(p.issued, h.expires.min(doc.plan.order.body.expires))
            && receipt.body.admitted
            && receipt.matches(doc)
            && receipt.body.recorded_ms <= h.issued
            && h.issued <= p.issued
            && p.issued < h.expires
            && h.host == policy.host
            && job.memory_gb() <= h.memory_gib
            && h.memory_gib <= policy.memory_gib
            && h.host.owner == i.owner
            && policy.allows(&job, &doc.plan.order.body, offer)
            && c.admission == receipt.body.admission
            && c.order == i.order
            && c.job == i.job
    }

    pub fn fits(&self, now: i64, limit: i64) -> bool {
        self.minimum_ms > 0
            && now > 0
            && i128::from(now) + i128::from(self.minimum_ms) < i128::from(limit)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialPoll {
    pub claim: Signed<Dispatch>,
    pub endorsement: Signed<Endorsement>,
    pub request: Request,
}

pub struct Requirement {
    pub intent: String,
    pub minimum_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endorsement {
    pub dispatch: String,
}

impl Record for Endorsement {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/trial/reservation/v1").field(&self.dispatch)
    }
}

impl Endorsement {
    pub fn attest(
        claim: &Signed<Dispatch>,
        request: &Request,
        enforcer: &SecretKey,
    ) -> Option<Signed<Self>> {
        let host = &request.hold.body.host;
        if host.enforcer != enforcer.public_key()
            || !request.authentic(host)
            || !claim.authentic(&host.device.execution)
            || claim.body.poll != request.poll.body.reference()
        {
            return None;
        }
        Self {
            dispatch: claim.body.reference(),
        }
        .sign(enforcer)
        .ok()
    }
}

impl TrialPoll {
    pub fn sign(
        doc: &Admission,
        receipt: &Signed<Receipt>,
        policy: &Policy,
        request: Request,
        terms: Requirement,
        key: &SecretKey,
        endorse: impl FnOnce(&Signed<Dispatch>, &Request) -> Option<Signed<Endorsement>>,
    ) -> Option<Self> {
        let i = doc.intent();
        let body = Dispatch {
            admission: receipt.body.admission.clone(),
            order: i.order.clone(),
            job: i.job.clone(),
            intent: terms.intent,
            poll: request.poll.body.reference(),
            minimum_ms: terms.minimum_ms,
        };
        if key.public_key() != policy.host.device.execution
            || !body.approved(&request, doc, receipt, policy)
        {
            return None;
        }
        let claim = body.sign(key).ok()?;
        let endorsement = endorse(&claim, &request)?;
        let value = Self {
            claim,
            endorsement,
            request,
        };
        value.authentic().then_some(value)
    }

    pub fn authentic(&self) -> bool {
        let host = &self.request.hold.body.host;
        let c = &self.claim.body;
        c.valid_for(&self.request)
            && self.request.authentic(host)
            && self.claim.authentic(&host.device.execution)
            && self.endorsement.body.dispatch == c.reference()
            && self.endorsement.authentic(&host.enforcer)
    }

    pub fn matches_award(
        &self,
        doc: &Admission,
        receipt: &Signed<Receipt>,
        policy: &Policy,
        a: &Award,
    ) -> bool {
        self.matches(doc, receipt, policy) && self.selects(doc, policy, a)
    }

    fn selects(&self, doc: &Admission, policy: &Policy, a: &Award) -> bool {
        let Some(job) = doc.plan.verified() else {
            return false;
        };
        let hold = &self.request.hold.body;
        let g = &a.grant.body;
        g.reservation == hold.reservation
            && self.request.poll.body.issued <= g.issued
            && g.expires <= hold.expires
            && self
                .claim
                .body
                .fits(g.issued, g.expires.min(a.permit.body.expires))
            && g.offer == hold.offer
            && a.grant.permits(
                &policy.host.owner.guild.key,
                std::slice::from_ref(&a.permit),
            )
            && a.assignment(&job, &doc.plan)
                .selection(&policy.host.owner)
                .is_some_and(|signed| {
                    signed.reference() == hold.offer && signed.issued <= hold.issued
                })
    }

    pub fn matches(&self, doc: &Admission, receipt: &Signed<Receipt>, policy: &Policy) -> bool {
        self.authentic()
            && self
                .claim
                .body
                .approved(&self.request, doc, receipt, policy)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchAnswer {
    pub dispatch: String,
    pub allocation: String,
}

impl Record for DispatchAnswer {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/trial/dispatch-answer/v1")
            .field(&self.dispatch)
            .field(&self.allocation)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialReply {
    pub confirmation: Signed<DispatchAnswer>,
    pub decision: Disposition,
}

impl TrialReply {
    fn bound_to(&self, poll: &TrialPoll) -> bool {
        let host = &poll.request.hold.body.host;
        let c = &self.confirmation;
        let d = &self.decision;
        c.authentic(&host.owner.guild.key)
            && c.body.dispatch == poll.claim.body.reference()
            && c.body.allocation == d.answer.body.reference()
            && d.authentic(host, &poll.request)
    }

    pub fn matches(
        &self,
        poll: &TrialPoll,
        doc: &Admission,
        receipt: &Signed<Receipt>,
        policy: &Policy,
    ) -> bool {
        poll.matches(doc, receipt, policy)
            && self.bound_to(poll)
            && self
                .decision
                .award
                .as_ref()
                .is_none_or(|a| poll.selects(doc, policy, a))
    }
}
