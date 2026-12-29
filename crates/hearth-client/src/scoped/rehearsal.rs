use super::*;
use crate::invitation::Transcript;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rehearsal {
    pub commitment: String,
    pub id: String,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Rehearsal {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/replay/rehearsal/v1")
            .field(&self.commitment)
            .field(&self.id)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

pub struct Archive<'a> {
    pub file: &'a Submission,
    pub recorded: i64,
    pub link: Option<&'a Transcript>,
    pub selection: &'a Selection,
    pub budget: &'a Committed,
    pub rehearsal: &'a Signed<Rehearsal>,
}

pub struct Replay<'a> {
    pub(super) job: ScopedJob,
    pub(super) selection: &'a Selection,
    pub(super) scope: &'a Rehearsal,
    pub(super) limits: &'a Limits,
    pub(super) link: Option<&'a Transcript>,
    pub(super) as_of: i64,
}

impl<'a> Archive<'a> {
    pub fn check(&self, requester: &Account, writer: &Account, as_of: i64) -> Option<Replay<'a>> {
        let job = self.file.verify(requester, self.recorded)?;
        let r = &self.rehearsal.body;
        let s = self.selection;
        let charge = Charge::shard(&job, s.choice.body.shard)?;
        let at = s.choice.body.issued;
        if !id(&r.id)
            || !self.rehearsal.authentic(&requester.key)
            || r.issued > as_of
            || r.issued >= r.expires
            || r.expires > self.budget.preparation.pledge.body.expires
            || r.commitment != self.budget.commitment.body.reference()
            || !s.authentic(self.file, self.recorded, requester, writer, self.link, at)
            || !s.authentic(
                self.file,
                self.recorded,
                requester,
                writer,
                self.link,
                r.issued,
            )
            || !self.budget.matches_choice(s, charge, r.issued)
        {
            return None;
        }
        Some(Replay {
            job,
            selection: s,
            scope: r,
            limits: &self.budget.preparation.limits,
            link: self.link,
            as_of,
        })
    }
}

impl Replay<'_> {
    pub fn job(&self) -> &ScopedJob {
        &self.job
    }
    pub fn selection(&self) -> &Selection {
        self.selection
    }
    pub fn rehearsal(&self) -> &Rehearsal {
        self.scope
    }
    pub fn transcript(&self) -> Option<&Transcript> {
        self.link
    }
    pub fn observed(&self, when: i64) -> bool {
        when <= self.as_of && (self.scope.issued..self.scope.expires).contains(&when)
    }
}
