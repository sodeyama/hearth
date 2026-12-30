use super::*;
use hearth_core::WorkloadPrimitive;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapacityQuery {
    pub owner: Account,
    pub devices: Vec<Device>,
    pub primitive: WorkloadPrimitive,
    pub model: String,
    pub runtimes: Vec<String>,
    pub memory_gib: u32,
}

impl CapacityQuery {
    pub fn valid(&self) -> bool {
        self.owner.valid()
            && self.devices.len() <= MAX_DEVICES
            && Inventory::valid_devices(&self.owner, &self.devices)
            && self.primitive != WorkloadPrimitive::TrainLocalStep
            && digest(&self.model)
            && (1..=8).contains(&self.runtimes.len())
            && self
                .runtimes
                .iter()
                .enumerate()
                .all(|(i, r)| runtime(r) && !self.runtimes[..i].contains(r))
            && self.memory_gib > 0
    }
}

#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Constraint {
    StopRequested,
    IntakeClosed,
    Stale,
    NoConsent,
    Withdrawn,
    Expired,
    IncompatibleWork,
    DifferentModel,
    UnsupportedRuntime,
    InsufficientMemory,
    OwnerBusy,
    PoolBusy,
    ReservationUnverified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Classification {
    pub target: Target,
    pub reason: Constraint,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preflight {
    pub query: CapacityQuery,
    pub rows: Vec<Classification>,
}

impl Preflight {
    pub const TTL_SECONDS: i64 = 45;

    pub fn answers(&self, owner: &Account, q: &CapacityQuery) -> bool {
        owner == &q.owner
            && q.valid()
            && &self.query == q
            && self.rows.len() == q.devices.len()
            && self
                .rows
                .iter()
                .zip(&q.devices)
                .all(|(row, d)| row.target == d.target)
    }
}
