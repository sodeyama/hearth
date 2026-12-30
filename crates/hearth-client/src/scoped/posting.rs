use super::*;
use crate::introduction::Guild;
use hearth_core::PeerCredit;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Posting {
    pub home: Guild,
    pub provider: Guild,
    pub number: u64,
    pub previous: String,
    pub rehearsal: String,
    pub sample: String,
    pub votes: Vec<String>,
    pub verified: bool,
    pub writer_ncu: f64,
    pub scores_ncu: Vec<f64>,
    pub total_ncu: f64,
    pub posted: i64,
}

impl Record for Posting {
    fn payload(&self) -> SigningPayload {
        let mut p = SigningPayload::new("hearth/scoped/journal/posting/v1")
            .field(&self.home.domain)
            .field(&self.home.key)
            .field(&self.provider.domain)
            .field(&self.provider.key)
            .field(self.number.to_be_bytes())
            .field(&self.previous)
            .field(&self.rehearsal)
            .field(&self.sample)
            .field((self.votes.len() as u32).to_be_bytes());
        for vote in &self.votes {
            p = p.field(vote);
        }
        p = p
            .field(if self.verified { "verified" } else { "refuted" })
            .field(self.writer_ncu.to_bits().to_be_bytes());
        for score in &self.scores_ncu {
            p = p.field(score.to_bits().to_be_bytes());
        }
        p.field(self.total_ncu.to_bits().to_be_bytes())
            .field(self.posted.to_be_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ack {
    pub posting: String,
    pub acknowledged: i64,
}

impl Record for Ack {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/journal/ack/v1")
            .field(&self.posting)
            .field(self.acknowledged.to_be_bytes())
    }
}

impl Signed<Ack> {
    pub fn acknowledges(
        &self,
        line: &Signed<Posting>,
        home: &Guild,
        provider: &Guild,
        now: i64,
    ) -> bool {
        &line.body.home == home
            && &line.body.provider == provider
            && line.authentic(&home.key)
            && self.authentic(&provider.key)
            && self.body.posting == line.body.reference()
            && (line.body.posted..=now).contains(&self.body.acknowledged)
    }
}

impl Posting {
    pub fn cost(&self) -> Option<f64> {
        if self.scores_ncu.len() != self.votes.len() || !(2..=3).contains(&self.votes.len()) {
            return None;
        }
        let mut c = PeerCredit::default();
        for &n in self
            .scores_ncu
            .iter()
            .chain(std::iter::once(&self.writer_ncu))
        {
            if n.to_bits() != 0 {
                c.count_delivery(n).ok()?;
            }
        }
        Some(c.delivered_ncu)
    }
}

impl Received<'_> {
    pub fn posting(
        &self,
        votes: &[Opinion],
        eligible: &[Account],
        last: Option<&Signed<Posting>>,
        posted: i64,
    ) -> Option<Posting> {
        let verdict = self.judge(votes, eligible)?;
        if !matches!(verdict.finding, Finding::Verified | Finding::Refuted)
            || posted > self.scope.as_of
            || votes.iter().any(|v| v.vote.body.issued > posted)
        {
            return None;
        }
        let scope = self.scope;
        let w = &scope.selection.route.willing.body;
        let home = &w.requester.guild;
        let provider = &w.writer.guild;
        let mut tally = PeerCredit::default();
        let (number, previous) = match last {
            Some(s) => {
                let entry = &s.body;
                if &entry.home != home
                    || &entry.provider != provider
                    || !s.authentic(&home.key)
                    || entry.posted > posted
                    || entry.number == 0
                    || entry.rehearsal == scope.scope.reference()
                    || !entry.total_ncu.is_finite()
                    || entry.total_ncu.is_sign_negative()
                {
                    return None;
                }
                tally.delivered_ncu = entry.total_ncu;
                (entry.number.checked_add(1)?, entry.reference())
            }
            None => (1, "0".repeat(64)),
        };
        let verified = verdict.finding == Finding::Verified;
        let writer_ncu = if verified {
            scope.job.draft().ncu_per_shard
        } else {
            0.0
        };
        if verified {
            tally.count_delivery(writer_ncu).ok()?;
        }
        let entry = Posting {
            home: home.clone(),
            provider: provider.clone(),
            number,
            previous,
            rehearsal: scope.scope.reference(),
            sample: self.sample.reference(),
            votes: votes.iter().map(|v| v.vote.body.reference()).collect(),
            verified,
            writer_ncu,
            scores_ncu: votes
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    if verdict.agreeing.contains(&i) {
                        v.task.quote
                    } else {
                        0.0
                    }
                })
                .collect(),
            total_ncu: tally.delivered_ncu,
            posted,
        };
        entry.cost()?;
        Some(entry)
    }

    pub fn verifies_posting(
        &self,
        votes: &[Opinion],
        eligible: &[Account],
        last: Option<&Signed<Posting>>,
        line: &Signed<Posting>,
    ) -> bool {
        let home = &self.scope.job.draft().review.requester.guild;
        line.authentic(&home.key)
            && self
                .posting(votes, eligible, last, line.body.posted)
                .is_some_and(|expected| {
                    expected == line.body && expected.reference() == line.body.reference()
                })
    }
}
