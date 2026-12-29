use super::*;
use crate::{auth::sha256_hex, managed::CheckedResult};
use hearth_core::ShardOutput;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Written {
    pub rehearsal: String,
    pub task: String,
    pub result: String,
    pub output: String,
    pub bytes: u32,
    pub observed: i64,
}

impl Record for Written {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/replay/written/v1")
            .field(&self.rehearsal)
            .field(&self.task)
            .field(&self.result)
            .field(&self.output)
            .field(self.bytes.to_be_bytes())
            .field(self.observed.to_be_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Testimony {
    pub writer: Signed<Written>,
    pub operator: Signed<Written>,
}

impl Replay<'_> {
    pub(super) fn record(
        &self,
        o: &ShardOutput,
        review: &CheckedResult,
        observed: i64,
    ) -> Option<Written> {
        if !self.observed(observed) {
            return None;
        }
        let c = review.commitment();
        Some(Written {
            rehearsal: self.scope.reference(),
            task: c.task().into(),
            result: c.digest().into(),
            output: sha256_hex(&o.bytes),
            bytes: c.bytes(),
            observed,
        })
    }

    pub fn delivered(
        &self,
        statement: &Testimony,
        o: &ShardOutput,
        answers: &[f64],
    ) -> Option<CheckedResult> {
        let author = &self.selection.route.willing.body.writer;
        let signed = &statement.writer;
        if !signed.authentic(&author.key)
            || !statement.operator.authentic(&author.guild.key)
            || signed.body != statement.operator.body
        {
            return None;
        }
        let checked = self.job.check_writing(self.selection, o, answers)?;
        let expected = self.record(o, &checked, signed.body.observed)?;
        (expected == signed.body).then_some(checked)
    }
}
