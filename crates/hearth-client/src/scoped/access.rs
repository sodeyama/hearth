use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Lookup {
    List { after: String },
    Show { job: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Inspect {
    pub requester: Account,
    pub target: Lookup,
    pub request: String,
    pub issued: i64,
}

impl Record for Inspect {
    fn payload(&self) -> SigningPayload {
        let p = self
            .requester
            .fields(SigningPayload::new("hearth/scoped/inspect/v1"));
        let p = match &self.target {
            Lookup::List { after } => p.field("list").field(after),
            Lookup::Show { job } => p.field("show").field(job),
        };
        p.field(&self.request).field(self.issued.to_be_bytes())
    }
}

impl Signed<Inspect> {
    pub fn asked(&self, caller: &Account, now: i64) -> bool {
        let q = &self.body;
        let target = match &q.target {
            Lookup::List { after } => after.is_empty() || is_lower_hex(after, 32),
            Lookup::Show { job } => is_lower_hex(job, 32),
        };
        target
            && caller == &q.requester
            && caller.valid()
            && id(&q.request)
            && recent(q.issued, now)
            && self.authentic(&caller.key)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    pub willingness: String,
    pub signer: String,
    pub issued: i64,
}

impl Record for Refusal {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/refuse/v1")
            .field(&self.willingness)
            .field(&self.signer)
            .field(self.issued.to_be_bytes())
    }
}

impl Signed<Refusal> {
    pub fn ends(&self, willing: &Signed<Willing>, now: i64) -> bool {
        let w = &willing.body;
        let r = &self.body;
        w.requester.valid()
            && w.writer.valid()
            && w.issued > 0
            && (w.issued..=now).contains(&r.issued)
            && r.willingness == w.reference()
            && willing.authentic(&w.writer.key)
            && [&w.writer.key, &w.writer.guild.key, &w.requester.guild.key].contains(&&r.signer)
            && self.authentic(&r.signer)
    }
}
