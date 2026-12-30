use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolHold {
    pub host: Host,
    pub offer: String,
    pub reservation: String,
    pub epoch: i64,
    pub memory_gib: u32,
    pub issued: i64,
    pub expires: i64,
}

impl Statement for PoolHold {
    fn valid(&self) -> bool {
        self.host.valid()
            && digest(&self.offer)
            && digest(&self.reservation)
            && self.epoch > 0
            && self.memory_gib > 0
            && period(self.issued, self.expires)
    }
}

impl Record for PoolHold {
    fn payload(&self) -> SigningPayload {
        self.host
            .fields(SigningPayload::new("hearth/managed/hold/v1"))
            .field(&self.offer)
            .field(&self.reservation)
            .field(self.epoch.to_be_bytes())
            .field(self.memory_gib.to_be_bytes())
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub home: Guild,
    pub target: Target,
    pub offer: String,
    pub hold: String,
    pub id: String,
    pub issued: i64,
}

impl Statement for Poll {
    fn valid(&self) -> bool {
        self.home.valid()
            && self.target.valid()
            && digest(&self.offer)
            && digest(&self.hold)
            && id(&self.id)
            && self.issued > 0
    }
}
impl Record for Poll {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/poll/v1")
            .field(&self.home.domain)
            .field(&self.home.key)
            .field(&self.target.id)
            .field(self.target.generation.to_be_bytes())
            .field(&self.offer)
            .field(&self.hold)
            .field("managed/poll")
            .field(&self.id)
            .field(self.issued.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub poll: Signed<Poll>,
    pub hold: Signed<PoolHold>,
}

impl Request {
    pub fn authentic(&self, pin: &Host) -> bool {
        let p = &self.poll.body;
        let h = &self.hold.body;
        &h.host == pin
            && h.valid()
            && p.valid()
            && p.home == pin.owner.guild
            && p.target == pin.device.target
            && p.offer == h.offer
            && p.hold == h.reference()
            && self.poll.authentic(&pin.device.execution)
            && self.hold.authentic(&pin.enforcer)
    }
    pub fn current(&self, pin: &Host, now: i64) -> bool {
        let p = &self.poll.body;
        let h = &self.hold.body;
        self.authentic(pin)
            && h.issued <= p.issued
            && p.issued <= now
            && now < h.expires
            && now - p.issued <= crate::auth::MAX_CLOCK_SKEW_MS
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Granted,
    Waiting,
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allocation {
    pub poll: String,
    pub outcome: Outcome,
    pub grant: String,
    pub permit: String,
    pub decided: i64,
}

impl Statement for Allocation {
    fn valid(&self) -> bool {
        digest(&self.poll)
            && self.decided > 0
            && match self.outcome {
                Outcome::Granted => digest(&self.grant) && digest(&self.permit),
                Outcome::Waiting | Outcome::Refused => {
                    self.grant.is_empty() && self.permit.is_empty()
                }
            }
    }
}
impl Record for Allocation {
    fn payload(&self) -> SigningPayload {
        let outcome = match self.outcome {
            Outcome::Granted => "granted",
            Outcome::Waiting => "waiting",
            Outcome::Refused => "refused",
        };
        SigningPayload::new("hearth/managed/allocation/v1")
            .field(&self.poll)
            .field(outcome)
            .field(&self.grant)
            .field(&self.permit)
            .field(self.decided.to_be_bytes())
    }
}

impl Signed<Allocation> {
    pub fn answers(
        &self,
        pin: &Host,
        request: &Request,
        work: Option<(&Signed<Grant>, &Signed<Permit>)>,
    ) -> bool {
        let a = &self.body;
        let p = &request.poll.body;
        let h = &request.hold.body;
        let k = &pin.owner.guild.key;
        if !request.authentic(pin)
            || (a.outcome != Outcome::Refused && !request.current(pin, a.decided))
            || !a.valid()
            || !self.authentic(k)
            || p.reference() != a.poll
        {
            return false;
        }
        match (a.outcome, work) {
            (Outcome::Waiting | Outcome::Refused, None) => true,
            (Outcome::Granted, Some((grant, permit))) => {
                let g = &grant.body;
                g.reference() == a.grant
                    && g.offer == p.offer
                    && g.reservation == h.reservation
                    && g.issued == a.decided
                    && g.expires <= h.expires
                    && permit.body.reference() == a.permit
                    && grant.permits(k, std::slice::from_ref(permit))
            }
            _ => false,
        }
    }
}
