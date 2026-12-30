use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    Finished,
    Interrupted,
    NoStart,
}

impl Ending {
    fn code(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Interrupted => "interrupted",
            Self::NoStart => "no_start",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handback {
    pub grant: String,
    pub reservation: String,
    pub unit: String,
    pub ending: Ending,
    pub result: String,
    pub exit: String,
    pub confirmation: String,
    pub observed: i64,
}

fn fingerprint(value: &str) -> bool {
    digest(value) && value.bytes().any(|c| c != b'0')
}

impl Statement for Handback {
    fn valid(&self) -> bool {
        digest(&self.grant)
            && digest(&self.reservation)
            && (fingerprint(&self.unit) || (self.ending == Ending::NoStart && self.unit.is_empty()))
            && match self.ending {
                Ending::Finished => digest(&self.result),
                Ending::Interrupted | Ending::NoStart => self.result.is_empty(),
            }
            && fingerprint(&self.exit)
            && fingerprint(&self.confirmation)
            && self.observed > 0
    }
}
impl Record for Handback {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/return/v1")
            .field(&self.grant)
            .field(&self.reservation)
            .field(&self.unit)
            .field(self.ending.code())
            .field(&self.result)
            .field(&self.exit)
            .field(&self.confirmation)
            .field(self.observed.to_be_bytes())
    }
}

impl Signed<Handback> {
    pub fn returned(&self, pin: &Host, r: &Request, value: &Disposition, now: i64) -> bool {
        let Some(a) = &value.award else { return false };
        let g = &a.grant.body;
        let h = &self.body;
        value.authentic(pin, r)
            && self.authentic(&pin.enforcer)
            && h.valid()
            && h.grant == g.reference()
            && h.reservation == g.reservation
            && (g.issued..=now).contains(&h.observed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Surrender {
    pub grant: String,
    pub handback: String,
    pub issued: i64,
}

impl Statement for Surrender {
    fn valid(&self) -> bool {
        digest(&self.grant) && digest(&self.handback) && self.issued > 0
    }
}
impl Record for Surrender {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/surrender/v1")
            .field(&self.grant)
            .field(&self.handback)
            .field(self.issued.to_be_bytes())
    }
}
impl Signed<Surrender> {
    pub fn gives_up(
        &self,
        pin: &Host,
        r: &Request,
        value: &Disposition,
        proof: &Signed<Handback>,
        now: i64,
    ) -> bool {
        let s = &self.body;
        proof.returned(pin, r, value, now)
            && self.authentic(&pin.device.execution)
            && s.valid()
            && s.grant == proof.body.grant
            && s.handback == proof.body.reference()
            && (proof.body.observed..=now).contains(&s.issued)
    }
}
