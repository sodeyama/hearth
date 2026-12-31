#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub offer: String,
    pub minimum_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delay {
    PoolBusy,
    Unavailable,
    StopRequested,
    IntakeClosed,
    Expired,
    Stale,
    NoOpenShard,
    OrderLimit,
    OwnerBusy,
    TooShort,
    AwaitingReservation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub offer: String,
    pub occupied: bool,
    pub delay: Delay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Distribution {
    pub order: String,
    pub observed_ms: i64,
    pub open: u32,
    pub outstanding: u32,
    pub offers: Vec<Placement>,
}
