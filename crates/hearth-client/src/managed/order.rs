use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum OrderRuntime {
    Single(String),
    ByOffer(Vec<String>),
    Isolated { isolated: Vec<String> },
}

impl OrderRuntime {
    pub(super) fn valid(&self, role: Role, count: usize) -> bool {
        match self {
            Self::Single(r) => runtime(r),
            Self::ByOffer(pins) => {
                role == Role::Generate
                    && (2..=MAX_DEVICES).contains(&count)
                    && pins.len() == count
                    && pins.iter().all(|r| runtime(r))
                    && pins.iter().any(|r| r != &pins[0])
            }
            Self::Isolated { isolated } => {
                role == Role::Generate
                    && (1..=MAX_DEVICES).contains(&count)
                    && isolated.len() == count
                    && isolated.iter().all(|pin| runtime(pin))
            }
        }
    }

    pub(super) fn approved(&self, job: &ApprovedJob) -> bool {
        let allowed = &job.workload().runtimes;
        match self {
            Self::Single(r) => allowed.contains(r),
            Self::ByOffer(pins) | Self::Isolated { isolated: pins } => {
                pins.iter().all(|r| allowed.contains(r))
            }
        }
    }

    pub(super) fn domain(&self) -> &'static str {
        match self {
            Self::Single(_) => "hearth/managed/order/v1",
            Self::ByOffer(_) => "hearth/managed/order/v2",
            Self::Isolated { .. } => "hearth/trial/order/v1",
        }
    }

    pub(super) fn fields(&self, p: SigningPayload) -> SigningPayload {
        match self {
            Self::Single(r) => p.field(r),
            Self::ByOffer(pins) | Self::Isolated { isolated: pins } => {
                let count = u32::try_from(pins.len()).unwrap_or(u32::MAX);
                pins.iter()
                    .fold(p.field(count.to_be_bytes()), SigningPayload::field)
            }
        }
    }
}

impl Order {
    pub fn is_isolated(&self) -> bool {
        matches!(self.runtime, OrderRuntime::Isolated { .. })
    }

    pub fn runtime_for(&self, reference: &str) -> Option<&str> {
        if !self.valid() {
            return None;
        }
        let index = self.offers.iter().position(|r| r == reference)?;
        match &self.runtime {
            OrderRuntime::Single(r) => Some(r),
            OrderRuntime::ByOffer(pins) | OrderRuntime::Isolated { isolated: pins } => {
                pins.get(index).map(String::as_str)
            }
        }
    }
}
