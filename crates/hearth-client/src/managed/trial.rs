use super::*;
use hearth_core::SecretKey;
mod dispatch;
mod distribution;
pub use dispatch::{Dispatch, DispatchAnswer, Endorsement, Requirement, TrialPoll, TrialReply};
pub use distribution::{Delay, Distribution, Estimate, Placement};
mod lookup;
pub use lookup::{DispatchInquiry, DispatchStatus};
mod reply;
pub use reply::{Answer, Inquiry, Receipt};

pub const LIMIT: usize = 512 * 1024;
const ROUTE: &str = "isolated-owner";

fn compact(record: &impl Serialize) -> Option<Vec<u8>> {
    serde_json::to_vec(record).ok().filter(|b| b.len() <= LIMIT)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub proposal: String,
    pub revision: u32,
    pub prepared_ms: i64,
    pub deadline_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub version: u32,
    pub route: String,
    pub owner: Account,
    pub request: String,
    pub review: Review,
    pub job: String,
    pub manifest: String,
    pub order: String,
    pub plan: String,
    pub max_debit_ncu: u64,
    pub publish: bool,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Intent {
    fn payload(&self) -> SigningPayload {
        self.owner
            .fields(SigningPayload::new("hearth/trial/intent/v1"))
            .field(self.version.to_be_bytes())
            .field(&self.route)
            .field(&self.request)
            .field(&self.review.proposal)
            .field(self.review.revision.to_be_bytes())
            .field(self.review.prepared_ms.to_be_bytes())
            .field(self.review.deadline_ms.to_be_bytes())
            .field(&self.job)
            .field(&self.manifest)
            .field(&self.order)
            .field(&self.plan)
            .field(self.max_debit_ncu.to_be_bytes())
            .field([u8::from(self.publish)])
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Intent {
    pub fn prepare(plan: &OwnerPlan, review: Review, request: String, issued: i64) -> Option<Self> {
        let job = plan.verified()?;
        let o = &plan.order.body;
        let expires = o.expires.min(review.deadline_ms);
        if !o.is_isolated()
            || o.generation != 1
            || !period(review.prepared_ms, review.deadline_ms)
            || !period(issued, expires)
            || issued < o.issued.max(review.prepared_ms)
            || review.revision == 0
            || !id(&review.proposal)
            || !id(&request)
            || request == review.proposal
            || request == o.id
            || request == job.id()
        {
            return None;
        }
        Some(Self {
            version: 1,
            route: ROUTE.into(),
            owner: job.requester().clone(),
            request,
            review,
            job: job.id().into(),
            manifest: job.digest().into(),
            order: o.reference(),
            plan: sha256_hex(&compact(plan)?),
            max_debit_ncu: 0,
            publish: false,
            issued,
            expires,
        })
    }

    pub fn matches(&self, plan: &OwnerPlan) -> bool {
        let Some(mut expected) =
            Self::prepare(plan, self.review.clone(), self.request.clone(), self.issued)
        else {
            return false;
        };
        if self.expires > expected.expires || !period(self.issued, self.expires) {
            return false;
        }
        expected.expires = self.expires;
        expected == *self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Support {
    pub intent: String,
    pub participant: String,
    pub signed_ms: i64,
}

impl Record for Support {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/trial/support/v1")
            .field(&self.intent)
            .field(&self.participant)
            .field(self.signed_ms.to_be_bytes())
    }
}

impl Support {
    fn expected(intent: &Intent, offer: Option<&Signed<Offer>>, signed_ms: i64) -> Self {
        Self {
            intent: intent.reference(),
            signed_ms,
            participant: offer.map_or_else(|| "home".into(), |o| o.body.reference()),
        }
    }

    pub fn attest(
        intent: &Intent,
        plan: &OwnerPlan,
        signer: &SecretKey,
        now: i64,
    ) -> Option<Signed<Self>> {
        if !intent.matches(plan) || !(intent.issued..intent.expires).contains(&now) {
            return None;
        }
        let key = signer.public_key();
        let offer = if intent.owner.guild.key == key {
            None
        } else {
            Some(
                plan.offers
                    .iter()
                    .find(|o| o.body.device.execution == key)?,
            )
        };
        Self::expected(intent, offer, now).sign(signer).ok()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub intent: Intent,
    pub support: String,
    pub approved_ms: i64,
}
impl Record for Approval {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/trial/approval/v1")
            .field(self.intent.reference())
            .field(&self.support)
            .field(self.approved_ms.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admission {
    pub approval: Signed<Approval>,
    pub support: Vec<Signed<Support>>,
    pub plan: OwnerPlan,
}

fn proof(
    intent: &Intent,
    plan: &OwnerPlan,
    support: &[Signed<Support>],
    approved_ms: i64,
) -> Option<String> {
    if !(intent.issued..intent.expires).contains(&approved_ms) {
        return None;
    }
    if support.len() != plan.offers.len() + 1 || !intent.matches(plan) {
        return None;
    }
    let participants = std::iter::once(None).chain(plan.offers.iter().map(Some));
    for (s, offer) in support.iter().zip(participants) {
        let key = offer.map_or(&intent.owner.guild.key, |o| &o.body.device.execution);
        if !(intent.issued..=approved_ms).contains(&s.body.signed_ms)
            || s.body != Support::expected(intent, offer, s.body.signed_ms)
            || !s.authentic(key)
        {
            return None;
        }
    }
    Some(sha256_hex(&compact(&support)?))
}

impl Admission {
    pub fn approve(
        intent: Intent,
        plan: OwnerPlan,
        support: Vec<Signed<Support>>,
        expected: &str,
        owner: &SecretKey,
        now: i64,
    ) -> Option<Self> {
        if intent.reference() != expected
            || !(intent.issued..intent.expires).contains(&now)
            || owner.public_key() != intent.owner.key
        {
            return None;
        }
        let digest = proof(&intent, &plan, &support, now)?;
        let approval = Approval {
            intent,
            support: digest,
            approved_ms: now,
        }
        .sign(owner)
        .ok()?;
        let value = Self {
            approval,
            support,
            plan,
        };
        compact(&value)?;
        Some(value)
    }
    pub fn intent(&self) -> &Intent {
        &self.approval.body.intent
    }

    pub fn verified_bytes(&self) -> Option<Vec<u8>> {
        let raw = compact(self)?;
        let intent = self.intent();
        if self.approval.authentic(&intent.owner.key)
            && self.approval.body.support
                == proof(
                    intent,
                    &self.plan,
                    &self.support,
                    self.approval.body.approved_ms,
                )?
        {
            Some(raw)
        } else {
            None
        }
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > LIMIT {
            return None;
        }
        let doc: Self = serde_json::from_slice(bytes).ok()?;
        (doc.verified_bytes()? == bytes).then_some(doc)
    }
    pub fn digest(&self) -> Option<String> {
        Some(sha256_hex(&self.verified_bytes()?))
    }
}
