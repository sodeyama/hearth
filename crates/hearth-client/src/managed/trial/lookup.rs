use super::*;

const SKEW_MS: u64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchInquiry {
    pub dispatch: String,
    pub body: String,
    pub challenge: String,
    pub issued: i64,
}

impl Record for DispatchInquiry {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/trial/dispatch-lookup/v1")
            .field(&self.dispatch)
            .field(&self.body)
            .field(&self.challenge)
            .field(self.issued.to_be_bytes())
    }
}

impl TrialPoll {
    pub fn inquire(
        &self,
        challenge: String,
        issued: i64,
        key: &SecretKey,
    ) -> Option<Signed<DispatchInquiry>> {
        let query = DispatchInquiry {
            dispatch: self.claim.body.reference(),
            body: sha256_hex(&compact(self)?),
            challenge,
            issued,
        }
        .sign(key)
        .ok()?;
        query.current(self, issued).then_some(query)
    }
}

impl Signed<DispatchInquiry> {
    pub fn current(&self, poll: &TrialPoll, now: i64) -> bool {
        let q = &self.body;
        let p = &poll.request.poll.body;
        let host = &poll.request.hold.body.host;
        now > 0
            && q.issued > 0
            && q.issued >= p.issued
            && now.abs_diff(q.issued) <= SKEW_MS
            && id(&q.challenge)
            && q.challenge != p.id
            && q.challenge != poll.claim.body.intent
            && q.dispatch == poll.claim.body.reference()
            && compact(poll).is_some_and(|bytes| q.body == sha256_hex(&bytes))
            && poll.authentic()
            && self.authentic(&host.device.execution)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchStatus {
    pub lookup: String,
    pub dispatch: String,
    pub issued: i64,
    pub decision: Option<TrialReply>,
}

impl Record for DispatchStatus {
    fn payload(&self) -> SigningPayload {
        let p = SigningPayload::new("hearth/trial/dispatch-status/v1")
            .field(&self.lookup)
            .field(&self.dispatch)
            .field(self.issued.to_be_bytes());
        match &self.decision {
            None => p.field("absent"),
            Some(value) => {
                let r = &value.confirmation;
                p.field("decision")
                    .field(r.version.to_be_bytes())
                    .field(r.body.reference())
                    .field(&r.signature)
            }
        }
    }
}

impl Signed<DispatchStatus> {
    pub fn answers(
        &self,
        poll: &TrialPoll,
        query: &Signed<DispatchInquiry>,
        now: i64,
        doc: &Admission,
        receipt: &Signed<Receipt>,
        policy: &Policy,
    ) -> bool {
        let s = &self.body;
        let host = &poll.request.hold.body.host;
        s.lookup == query.body.reference()
            && s.dispatch == poll.claim.body.reference()
            && now.abs_diff(s.issued) <= SKEW_MS
            && query.current(poll, now)
            && query.current(poll, s.issued)
            && self.authentic(&host.owner.guild.key)
            && poll.matches(doc, receipt, policy)
            && s.decision.as_ref().is_none_or(|r| {
                r.matches(poll, doc, receipt, policy) && r.decision.answer.body.decided <= s.issued
            })
    }
}
