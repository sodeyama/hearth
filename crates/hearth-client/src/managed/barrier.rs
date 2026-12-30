use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub owner: Account,
    pub device: Device,
    pub enforcer: String,
    pub pool: String,
    pub instance: String,
}

impl Host {
    pub fn valid(&self) -> bool {
        self.owner.valid()
            && self.device.valid(&self.owner)
            && digest(&self.pool)
            && id(&self.instance)
            && validate_public_key(&self.enforcer).is_ok()
            && self.enforcer != self.owner.key
            && self.enforcer != self.owner.guild.key
            && self.enforcer != self.device.execution
    }
    pub(crate) fn fields(&self, p: SigningPayload) -> SigningPayload {
        self.device
            .fields(self.owner.fields(p))
            .field(&self.enforcer)
            .field(&self.pool)
            .field(&self.instance)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Barrier {
    pub host: Host,
    pub request: String,
    pub revision: u32,
    pub mode: Kind,
    pub grant: String,
    pub attempt: u32,
    pub reservation: String,
}

impl Barrier {
    pub fn digest(&self) -> Option<String> {
        let bound = if self.attempt == 0 {
            self.grant.is_empty() && self.reservation.is_empty()
        } else {
            digest(&self.grant) && digest(&self.reservation)
        };
        if !self.host.valid()
            || !bound
            || !id(&self.request)
            || self.revision == 0
            || !matches!(self.mode, Kind::Intake | Kind::Finish | Kind::Emergency)
        {
            return None;
        }
        let p = self
            .host
            .fields(SigningPayload::new("hearth/managed/barrier/v1"))
            .field(&self.request)
            .field(self.revision.to_be_bytes())
            .field(self.mode.code())
            .field(&self.grant)
            .field(self.attempt.to_be_bytes())
            .field(&self.reservation);
        Some(sha256_hex(p.as_bytes()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Interrupting,
    Uncertain,
    Exited,
    Returned,
    Idle,
}

impl Stage {
    fn code(self) -> &'static str {
        match self {
            Self::Interrupting => "interrupting",
            Self::Uncertain => "uncertain",
            Self::Exited => "exited",
            Self::Returned => "returned",
            Self::Idle => "idle",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cessation {
    pub barrier: String,
    pub local_barrier: u32,
    pub stage: Stage,
    pub exit: String,
    pub handback: String,
    pub observed: i64,
}

impl Statement for Cessation {
    fn valid(&self) -> bool {
        digest(&self.barrier)
            && self.observed > 0
            && match self.stage {
                Stage::Interrupting | Stage::Uncertain => {
                    self.exit.is_empty() && self.handback.is_empty()
                }
                Stage::Exited | Stage::Idle => digest(&self.exit) && self.handback.is_empty(),
                Stage::Returned => digest(&self.exit) && digest(&self.handback),
            }
    }
}

impl Record for Cessation {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/cessation/v1")
            .field(&self.barrier)
            .field(self.local_barrier.to_be_bytes())
            .field(self.stage.code())
            .field(&self.exit)
            .field(&self.handback)
            .field(self.observed.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attestation {
    pub cessation: String,
    pub issued: i64,
}

impl Statement for Attestation {
    fn valid(&self) -> bool {
        digest(&self.cessation) && self.issued > 0
    }
}

impl Record for Attestation {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/attestation/v1")
            .field(&self.cessation)
            .field(self.issued.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub report: Signed<Cessation>,
    pub seal: Signed<Attestation>,
}

impl Proof {
    pub fn pending_return(
        &self,
        expected: &Barrier,
        local_floor: u32,
        stop_at: i64,
        now: i64,
    ) -> bool {
        self.verified(expected, local_floor, stop_at, now) == Some(Stage::Returned)
    }

    pub fn stage(
        &self,
        expected: &Barrier,
        local_floor: u32,
        closed_through: u32,
        stop_at: i64,
        now: i64,
    ) -> Option<Stage> {
        if closed_through < expected.revision {
            return None;
        }
        self.verified(expected, local_floor, stop_at, now)
    }

    fn verified(
        &self,
        expected: &Barrier,
        local_floor: u32,
        stop_at: i64,
        now: i64,
    ) -> Option<Stage> {
        let report = &self.report.body;
        let seal = &self.seal.body;
        let matches = match report.stage {
            Stage::Idle => expected.attempt == 0,
            Stage::Exited | Stage::Returned => expected.attempt != 0,
            Stage::Uncertain | Stage::Interrupting => true,
        };
        (matches
            && expected.digest()? == report.barrier
            && report.valid()
            && seal.valid()
            && report.local_barrier >= local_floor
            && stop_at > 0
            && report.observed >= stop_at
            && seal.issued >= report.observed
            && seal.issued <= now
            && self.report.authentic(&expected.host.device.execution)
            && self.seal.authentic(&expected.host.enforcer)
            && seal.cessation == report.reference())
        .then_some(report.stage)
    }
}
