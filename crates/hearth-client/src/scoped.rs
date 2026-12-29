use crate::{
    document::{Record, Signed},
    managed::{Account, ScopeApproval, ScopedJob},
};
use hearth_core::{SigningPayload, names::is_lower_hex};
use serde::{Deserialize, Serialize};

mod access;
pub use access::{Inspect, Lookup, Refusal};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub job: String,
    pub review: String,
    pub recorded_ms: i64,
    pub closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub rows: Vec<Status>,
    pub next: Option<String>,
    pub file: Option<Submission>,
}
mod machine;
pub use machine::{LocalState, Machine, Provision};
mod selection;
pub use selection::{Bid, Choice, Selection};
mod release;
pub use release::{BidBinding, NoStart, Release};
mod budget;
pub use budget::{Assessment, Charge, Limits, Terms};
mod pledge;
pub use pledge::{Commitment, Committed, Pledge, Preparation};
mod rehearsal;
pub use rehearsal::{Archive, Rehearsal, Replay};
mod written;
pub use written::{Testimony, Written};
mod private;
pub use private::{RecordedReturn, RegisteredExecution, WritingEvidence};
mod sample;
pub use sample::{Received, Sample};
mod vote;
pub use vote::{Opinion, Question, Vote};
mod decision;
pub use decision::{Finding, Verdict};
mod posting;
pub use posting::{Ack, Posting};
mod trial;
pub use trial::{ExecutionFile, PrivateDelivery, Trial};
mod fetch;
pub use fetch::{Artifact, Fetch};
mod publish;
pub use publish::{Observation, PublicFile, Report, Visibility};
mod route;
mod task;
pub use route::{Decision, Route, Willing, relationship};
#[cfg(test)]
mod tests;

fn id(value: &str) -> bool {
    is_lower_hex(value, 32) && value.bytes().any(|c| c != b'0')
}

fn recent(issued: i64, now: i64) -> bool {
    issued > 0 && (0..60_000).contains(&now.saturating_sub(issued))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub review: String,
    pub request: String,
    pub issued: i64,
}

impl Record for Stage {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/stage/v1")
            .field(&self.review)
            .field(&self.request)
            .field(self.issued.to_be_bytes())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub manifest: String,
    pub approval: ScopeApproval,
    pub stage: Signed<Stage>,
}

impl Submission {
    pub fn verify(&self, actor: &Account, at: i64) -> Option<ScopedJob> {
        let stage = &self.stage.body;
        if !recent(stage.issued, at)
            || !id(&stage.request)
            || !actor.valid()
            || !self.stage.authentic(&actor.key)
        {
            return None;
        }
        let job = self.approval.verify(&self.manifest, actor)?;
        (stage.review == job.draft().review.reference()).then_some(job)
    }
    pub fn requester(&self) -> &Account {
        &self.approval.review.body.requester
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Close {
    pub job: String,
    pub stage: String,
    pub request: String,
    pub issued: i64,
}

impl Record for Close {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/close/v1")
            .field(&self.job)
            .field(&self.stage)
            .field(&self.request)
            .field(self.issued.to_be_bytes())
    }
}

impl Signed<Close> {
    pub fn closes(
        &self,
        submission: &Submission,
        actor: &Account,
        recorded: i64,
        now: i64,
    ) -> bool {
        let c = &self.body;
        recent(c.issued, now)
            && c.issued >= recorded
            && id(&c.request)
            && c.request != submission.stage.body.request
            && c.stage == submission.stage.body.reference()
            && self.authentic(&actor.key)
            && submission
                .verify(actor, recorded)
                .is_some_and(|job| job.id() == c.job)
    }
}
