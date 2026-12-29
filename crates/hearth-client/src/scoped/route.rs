use super::*;
use crate::{
    auth::sha256_hex,
    introduction::Guild,
    invitation::{Phase, Side, Transcript},
};

fn window(begin: i64, end: i64, now: i64) -> bool {
    begin > 0 && (begin..end).contains(&now) && end - begin <= 900_000
}

pub fn relationship(
    home: &Guild,
    worker: &Guild,
    record: Option<&Transcript>,
    now: i64,
) -> Option<String> {
    if !home.valid() || !worker.valid() || now <= 0 {
        return None;
    }
    if home == worker {
        return record.is_none().then(String::new);
    }
    let doc = record?;
    if !doc.valid(now / 1000) || doc.phase(now / 1000) != Phase::Active {
        return None;
    }
    let invite = &doc.invitation.body;
    let side = invite.side(home)?;
    if &invite.endpoint(side.other()).guild != worker {
        return None;
    }
    let payload = SigningPayload::new("hearth/scoped/relationship/v1")
        .field(invite.reference())
        .field(doc.ack(Side::Initiator)?.body.reference())
        .field(doc.ack(Side::Recipient)?.body.reference());
    Some(sha256_hex(payload.as_bytes()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Willing {
    pub review: String,
    pub requester: Account,
    pub writer: Account,
    pub runtime: String,
    pub relationship: String,
    pub id: String,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Willing {
    fn payload(&self) -> SigningPayload {
        let p = SigningPayload::new("hearth/scoped/willing/v1").field(&self.review);
        self.writer
            .fields(self.requester.fields(p))
            .field(&self.runtime)
            .field(&self.relationship)
            .field(&self.id)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub willingness: String,
    pub issuer: Guild,
    pub ceiling_ncu: f64,
    pub issued: i64,
    pub expires: i64,
}
impl Record for Decision {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/decide/v1")
            .field(&self.willingness)
            .field(&self.issuer.domain)
            .field(&self.issuer.key)
            .field(self.ceiling_ncu.to_bits().to_be_bytes())
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Signed<Decision> {
    fn allows(&self, w: &Willing, issuer: &Guild, price: f64, now: i64) -> bool {
        let d = &self.body;
        &d.issuer == issuer
            && d.willingness == w.reference()
            && d.ceiling_ncu.is_finite()
            && price > 0.0
            && price <= d.ceiling_ncu
            && w.issued <= d.issued
            && d.expires <= w.expires
            && window(d.issued, d.expires, now)
            && self.authentic(&issuer.key)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub willing: Signed<Willing>,
    pub home: Signed<Decision>,
    pub partner: Option<Signed<Decision>>,
}

impl Route {
    pub fn permits(
        &self,
        job: &ScopedJob,
        writer: &Account,
        doc: Option<&Transcript>,
        now: i64,
    ) -> bool {
        let w = &self.willing.body;
        let d = job.draft();
        let home = &d.review.requester.guild;
        let foreign = &writer.guild;
        if &w.writer != writer
            || !d.assignment.writers.contains(writer)
            || w.requester != d.review.requester
            || w.review != d.review.reference()
            || !id(&w.id)
            || !window(w.issued, w.expires, now)
            || !d.workload.runtimes.contains(&w.runtime)
            || !self.willing.authentic(&writer.key)
            || !self.home.allows(w, home, d.ncu_per_shard, now)
            || relationship(home, foreign, doc, w.issued).as_ref() != Some(&w.relationship)
            || relationship(home, foreign, doc, now).as_ref() != Some(&w.relationship)
        {
            return false;
        }
        match self.partner.as_ref() {
            Some(p) => home != foreign && p.allows(w, foreign, d.ncu_per_shard, now),
            None => home == foreign,
        }
    }
    pub fn expires(&self) -> i64 {
        self.partner.as_ref().map_or(self.home.body.expires, |d| {
            d.body.expires.min(self.home.body.expires)
        })
    }
    pub fn reference(&self) -> String {
        let p = SigningPayload::new("hearth/scoped/route/v1")
            .field(self.willing.body.reference())
            .field(self.home.body.reference());
        let p = if let Some(d) = &self.partner {
            p.field([1]).field(d.body.reference())
        } else {
            p.field([0])
        };
        sha256_hex(p.as_bytes())
    }
}
