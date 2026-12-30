use super::*;
use crate::{introduction::Guild, invitation::Transcript};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Bid {
    pub route: String,
    pub id: String,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Bid {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/bid/v1")
            .field(&self.route)
            .field(&self.id)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Signed<Bid> {
    pub fn offered(&self, route: &Route, expected: &Guild, now: i64) -> bool {
        let b = &self.body;
        expected == &route.willing.body.writer.guild
            && self.authentic(&expected.key)
            && b.route == route.reference()
            && id(&b.id)
            && b.issued >= route.home.body.issued
            && route
                .partner
                .as_ref()
                .is_none_or(|p| p.body.issued <= b.issued)
            && b.issued > 0
            && (b.issued..b.expires).contains(&now)
            && b.expires <= route.expires()
            && b.expires - b.issued <= 60_000
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub stage: String,
    pub bid: String,
    pub job: String,
    pub shard: u32,
    pub attempt: u32,
    pub lease: String,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Choice {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/choice/v1")
            .field(&self.stage)
            .field(&self.bid)
            .field(&self.job)
            .field(self.shard.to_be_bytes())
            .field(self.attempt.to_be_bytes())
            .field(&self.lease)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub route: Route,
    pub bid: Signed<Bid>,
    pub choice: Signed<Choice>,
}

impl Selection {
    pub fn authentic(
        &self,
        file: &Submission,
        recorded: i64,
        author: &Account,
        writer: &Account,
        doc: Option<&Transcript>,
        now: i64,
    ) -> bool {
        let c = &self.choice.body;
        let b = &self.bid;
        let Some(job) = file.verify(author, recorded) else {
            return false;
        };
        let home = &author.guild;
        c.stage == file.stage.body.reference()
            && c.bid == b.body.reference()
            && c.job == job.id()
            && c.shard < job.draft().quote.shards
            && c.attempt > 0
            && id(&c.lease)
            && recorded <= b.body.issued
            && (c.issued..c.expires).contains(&now)
            && c.expires <= b.body.expires
            && self.choice.authentic(&home.key)
            && b.offered(&self.route, &writer.guild, c.issued)
            && self.route.permits(&job, writer, doc, b.body.issued)
            && self.route.permits(&job, writer, doc, now)
    }
}
