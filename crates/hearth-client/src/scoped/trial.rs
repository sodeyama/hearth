use super::*;
use crate::{
    invitation::Transcript,
    managed::{Grant, Permit, WritingProof},
};
use hearth_core::ShardOutput;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trial {
    pub selection: Selection,
    pub budget: Committed,
    pub approval: Signed<Rehearsal>,
}

impl Trial {
    pub fn replay<'a>(
        &'a self,
        file: &'a Submission,
        recorded: i64,
        link: Option<&'a Transcript>,
        requester: &Account,
        writer: &Account,
        now: i64,
    ) -> Option<Replay<'a>> {
        let archive = Archive {
            file,
            recorded,
            link,
            selection: &self.selection,
            budget: &self.budget,
            rehearsal: &self.approval,
        };
        archive.check(requester, writer, now)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateDelivery {
    pub writer: Signed<Written>,
    pub grant: Signed<Grant>,
    pub permit: Signed<Permit>,
    pub proof: WritingProof,
}

pub struct ExecutionFile<'a> {
    pub local: &'a LocalState<'a>,
    pub registered: &'a RegisteredExecution,
    pub provision: &'a Provision,
    pub binding: &'a Signed<BidBinding>,
}

impl ExecutionFile<'_> {
    fn evidence<'a>(&'a self, capture: &'a PrivateDelivery) -> WritingEvidence<'a> {
        WritingEvidence {
            registered: self.registered,
            provision: self.provision,
            binding: self.binding,
            grant: &capture.grant,
            permit: &capture.permit,
            returned: &capture.proof,
        }
    }
}

impl Replay<'_> {
    pub fn capture_return(
        &self,
        file: &ExecutionFile<'_>,
        capture: &PrivateDelivery,
        out: &ShardOutput,
        answers: &[f64],
    ) -> Option<RecordedReturn> {
        let author = &self.selection.route.willing.body.writer;
        if !capture.writer.authentic(&author.key) {
            return None;
        }
        let e = file.evidence(capture);
        self.record_return(file.local, &e, out, answers, capture.writer.body.observed)
    }
    pub fn witnessing(
        &self,
        file: &ExecutionFile<'_>,
        original: &RecordedReturn,
        capture: &PrivateDelivery,
        out: &ShardOutput,
        answers: &[f64],
    ) -> bool {
        let e = file.evidence(capture);
        let writer = &self.selection.route.willing.body.writer;
        let signed = &capture.writer;
        signed.authentic(&writer.key)
            && self
                .check_private(file.local, &e, original, out, answers, signed.body.observed)
                .is_some_and(|actual| actual == signed.body)
    }
}
