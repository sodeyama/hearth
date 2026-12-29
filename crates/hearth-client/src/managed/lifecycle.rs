use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Claim,
    Started,
    Renewed,
    Intake,
    Finish,
    Emergency,
    NoStart,
    Interrupted,
    Finished,
    Released,
}

impl Kind {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Claim => "claim",
            Self::Started => "started",
            Self::Renewed => "renewed",
            Self::Intake => "intake",
            Self::Finish => "finish",
            Self::Emergency => "emergency",
            Self::NoStart => "no_start",
            Self::Interrupted => "interrupted",
            Self::Finished => "finished",
            Self::Released => "released",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub grant: String,
    pub sequence: u32,
    pub previous: String,
    pub permit: String,
    pub kind: Kind,
    pub stop: String,
    pub local_barrier: u32,
    pub stop_revision: u32,
    pub result: String,
    pub observed: i64,
}

impl Statement for Event {
    fn valid(&self) -> bool {
        let proof = match self.kind {
            Kind::Intake | Kind::Finish | Kind::Emergency => {
                id(&self.stop) && self.result.is_empty()
            }
            Kind::Finished | Kind::Released => self.stop.is_empty() && digest(&self.result),
            _ => self.stop.is_empty() && self.result.is_empty(),
        };
        proof
            && digest(&self.grant)
            && self.sequence > 0
            && digest(&self.previous)
            && ((self.sequence == 1) == (self.grant == self.previous))
            && digest(&self.permit)
            && self.observed > 0
    }
}

impl Record for Event {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/event/v1")
            .field(&self.grant)
            .field(self.sequence.to_be_bytes())
            .field(&self.previous)
            .field(&self.permit)
            .field(self.kind.code())
            .field(&self.stop)
            .field(self.local_barrier.to_be_bytes())
            .field(self.stop_revision.to_be_bytes())
            .field(&self.result)
            .field(self.observed.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub grant: String,
    pub event: String,
    pub permit: String,
    pub role: Role,
    pub result: String,
    pub bytes: u32,
    pub issued: i64,
}

impl Statement for Delivery {
    fn valid(&self) -> bool {
        digest(&self.grant)
            && digest(&self.event)
            && digest(&self.permit)
            && digest(&self.result)
            && self.bytes > 0
            && self.issued > 0
    }
}

impl Record for Delivery {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/delivery/v1")
            .field(&self.grant)
            .field(&self.event)
            .field(&self.permit)
            .field(self.role.code())
            .field(&self.result)
            .field(self.bytes.to_be_bytes())
            .field(self.issued.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accepted {
    pub grant: String,
    pub permit: String,
    pub delivery: String,
    pub accepted: i64,
}

impl Statement for Accepted {
    fn valid(&self) -> bool {
        digest(&self.grant) && digest(&self.permit) && digest(&self.delivery) && self.accepted > 0
    }
}

impl Record for Accepted {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/accepted/v1")
            .field(&self.grant)
            .field(&self.permit)
            .field(&self.delivery)
            .field(self.accepted.to_be_bytes())
    }
}
