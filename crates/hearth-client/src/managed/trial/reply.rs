use super::*;

const SKEW_MS: u64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub request: String,
    pub admission: String,
    pub job: String,
    pub admitted: bool,
    pub recorded_ms: i64,
}

impl Record for Receipt {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/trial/receipt/v1")
            .field(&self.request)
            .field(&self.admission)
            .field(&self.job)
            .field([u8::from(self.admitted)])
            .field(self.recorded_ms.to_be_bytes())
    }
}

impl Signed<Receipt> {
    pub fn matches(&self, doc: &Admission) -> bool {
        let r = &self.body;
        let intent = doc.intent();
        r.request == intent.request
            && r.job == intent.job
            && r.recorded_ms >= doc.approval.body.approved_ms
            && (!r.admitted || (intent.issued..intent.expires).contains(&r.recorded_ms))
            && self.authentic(&intent.owner.guild.key)
            && doc.digest().as_ref() == Some(&r.admission)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inquiry {
    pub owner: Account,
    pub route: String,
    pub request: String,
    pub admission: String,
    pub challenge: String,
    pub issued: i64,
}

impl Record for Inquiry {
    fn payload(&self) -> SigningPayload {
        self.owner
            .fields(SigningPayload::new("hearth/trial/lookup/v1"))
            .field(&self.route)
            .field(&self.request)
            .field(&self.admission)
            .field(&self.challenge)
            .field(self.issued.to_be_bytes())
    }
}

impl Admission {
    pub fn inquire(
        &self,
        owner: &SecretKey,
        challenge: String,
        issued: i64,
    ) -> Option<Signed<Inquiry>> {
        let i = self.intent();
        if i.owner.key != owner.public_key()
            || !id(&challenge)
            || challenge == i.request
            || issued <= 0
        {
            return None;
        }
        Inquiry {
            owner: i.owner.clone(),
            route: i.route.clone(),
            request: i.request.clone(),
            admission: self.digest()?,
            challenge,
            issued,
        }
        .sign(owner)
        .ok()
    }
}

impl Signed<Inquiry> {
    pub fn current(&self, now: i64) -> bool {
        let q = &self.body;
        q.route == ROUTE
            && q.owner.valid()
            && id(&q.request)
            && id(&q.challenge)
            && q.request != q.challenge
            && digest(&q.admission)
            && now > 0
            && q.issued > 0
            && now.abs_diff(q.issued) <= SKEW_MS
            && self.authentic(&q.owner.key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub inquiry: String,
    pub receipt: Option<Signed<Receipt>>,
    pub issued: i64,
}
impl Record for Answer {
    fn payload(&self) -> SigningPayload {
        let p = SigningPayload::new("hearth/trial/answer/v1")
            .field(&self.inquiry)
            .field(self.issued.to_be_bytes());
        match &self.receipt {
            Some(r) => p
                .field("decision")
                .field(r.version.to_be_bytes())
                .field(r.body.reference())
                .field(&r.signature),
            None => p.field("absent"),
        }
    }
}
impl Signed<Answer> {
    pub fn answers(&self, doc: &Admission, query: &Signed<Inquiry>, now: i64) -> bool {
        let q = &query.body;
        let intent = doc.intent();
        self.body.inquiry == q.reference()
            && self.authentic(&intent.owner.guild.key)
            && intent.owner == q.owner
            && intent.request == q.request
            && query.current(now)
            && query.current(self.body.issued)
            && now.abs_diff(self.body.issued) <= SKEW_MS
            && doc.digest().as_ref() == Some(&q.admission)
            && self
                .body
                .receipt
                .as_ref()
                .is_none_or(|r| r.matches(doc) && r.body.recorded_ms <= self.body.issued)
    }
}
