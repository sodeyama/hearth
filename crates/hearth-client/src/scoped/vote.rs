use super::*;
use crate::managed::Task;
use hearth_core::Score;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub sample: String,
    pub auditor: Account,
    pub task: String,
    pub issued: i64,
    pub expires: i64,
}
impl Record for Question {
    fn payload(&self) -> SigningPayload {
        self.auditor
            .fields(SigningPayload::new("hearth/scoped/replay/question/v1").field(&self.sample))
            .field(&self.task)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vote {
    pub question: String,
    pub result: String,
    pub issued: i64,
}
impl Record for Vote {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/replay/vote/v1")
            .field(&self.question)
            .field(&self.result)
            .field(self.issued.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opinion {
    pub task: Task,
    pub question: Signed<Question>,
    pub consent: Signed<Question>,
    pub scores: Vec<Score>,
    pub vote: Signed<Vote>,
}

pub(super) fn same(a: &Account, b: &Account) -> bool {
    a.key == b.key
        || a.member
            .split_once('@')
            .zip(b.member.split_once('@'))
            .is_none_or(|((x, _), (y, _))| x.eq_ignore_ascii_case(y))
}

impl Received<'_> {
    pub fn question(
        &self,
        auditor: &Account,
        runtime: &str,
        slot: &str,
        issued: i64,
        expires: i64,
    ) -> Option<(Task, Question)> {
        let scope = self.scope;
        let d = scope.job.draft();
        let me = &d.review.requester;
        let writer = &scope.selection.route.willing.body.writer;
        if !auditor.valid()
            || auditor.guild != me.guild
            || same(me, auditor)
            || same(writer, auditor)
            || d.operators.iter().any(|g| g.key == auditor.key)
            || !scope.observed(issued)
            || issued < self.sample.accepted
            || expires <= issued
            || expires > scope.scope.expires
        {
            return None;
        }
        let task = scope
            .job
            .scoring_task(scope.selection, &self.draw, runtime, slot)?;
        let q = Question {
            sample: self.sample.reference(),
            auditor: auditor.clone(),
            task: task.digest()?,
            issued,
            expires,
        };
        Some((task, q))
    }

    pub fn agreed(
        &self,
        task: &Task,
        question: &Signed<Question>,
        consent: &Signed<Question>,
        eligible: &Account,
    ) -> bool {
        let q = &question.body;
        let home = &self.scope.job.draft().review.requester.guild;
        q == &consent.body
            && question.authentic(&home.key)
            && consent.authentic(&eligible.key)
            && self
                .question(eligible, &task.runtime, &task.slot, q.issued, q.expires)
                .is_some_and(|(t, expected)| &t == task && &expected == q)
    }

    pub fn checked_vote(&self, o: &Opinion, eligible: &Account) -> bool {
        let q = &o.question.body;
        let v = &o.vote.body;
        if !self.agreed(&o.task, &o.question, &o.consent, eligible)
            || !self.scope.observed(v.issued)
            || !(q.issued..q.expires).contains(&v.issued)
            || v.question != q.reference()
            || !o.vote.authentic(&eligible.key)
            || o.scores.len() != self.draw.places().len()
        {
            return false;
        }
        let ordered: Vec<_> = self
            .draw
            .places()
            .iter()
            .copied()
            .zip(o.scores.iter().copied())
            .collect();
        self.scope
            .job
            .check_scores(self.scope.selection, &self.draw, &o.task, &ordered)
            .is_some_and(|checked| checked.commitment().digest() == v.result)
    }
}
