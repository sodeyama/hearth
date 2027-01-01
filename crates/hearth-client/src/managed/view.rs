use super::*;

mod capacity;
pub use capacity::{CapacityQuery, Classification, Constraint, Preflight};

pub const PAGE: u32 = 64;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields, tag = "kind")]
pub enum Inspect {
    Inventory,
    Capabilities {},
    Capacity { query: Box<CapacityQuery> },
    Status { job: String, from: u32 },
    Stop { request_id: String },
}

impl Inspect {
    pub fn valid(&self) -> bool {
        match self {
            Self::Inventory | Self::Capabilities {} => true,
            Self::Capacity { query } => query.valid(),
            Self::Status { job, .. } => id(job),
            Self::Stop { request_id } => id(request_id),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspection {
    pub version: u32,
    pub broker_key: String,
    pub query: Inspect,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub version: u32,
    pub owner: Account,
    pub observed_at_ms: i64,
    pub data: Readout,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Readout {
    Capabilities {
        capacity_version: u32,
        managed_submission: bool,
        managed_intake: bool,
    },
    Capacity {
        report: Box<Preflight>,
    },
    Inventory {
        devices: Vec<Device>,
    },
    Status {
        page: Page,
    },
    Stop {
        request_id: String,
        revision: u32,
        counts: Counts,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub job: String,
    pub from: u32,
    pub targets: Vec<Target>,
    pub order_expires_ms: i64,
    pub counts: Totals,
    pub rows: Vec<Row>,
}

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    pub total: u32,
    pub open: u32,
    pub held: u32,
    pub pending_audit: u32,
    #[serde(default, skip_serializing_if = "zero")]
    pub audit_expired: u32,
    pub exhausted: u32,
}

fn zero(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Waiting,
    Retry,
    Assigned,
    StartReported,
    AwaitingReturn,
    PendingAudit,
    AuditExpired,
    Exhausted,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub shard: u32,
    pub phase: Phase,
    pub last: Option<RunInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunInfo {
    pub attempt: u32,
    pub device: Target,
    pub assigned_ms: i64,
    pub permit_expires_ms: i64,
    pub start: Option<StartTime>,
    pub stop_requested: bool,
    pub returned: Option<ReturnTime>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StartTime {
    pub started_ms: i64,
    pub recorded_ms: i64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReturnTime {
    pub recorded_ms: i64,
    pub ending: Ending,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit_deadline_ms: Option<i64>,
}

impl ReturnTime {
    fn deadline_matches(self, phase: Phase, now: i64) -> bool {
        match (self.audit_deadline_ms, phase) {
            (Some(end), Phase::AuditExpired) => {
                end <= now
                    && end.checked_sub(self.recorded_ms).is_some_and(|ms| {
                        ms % 3_600_000 == 0 && u32::try_from(ms / 3_600_000).is_ok()
                    })
            }
            (None, phase) => phase != Phase::AuditExpired,
            _ => false,
        }
    }
}

impl Page {
    pub fn next(&self) -> Option<u32> {
        let end = self
            .from
            .checked_add(u32::try_from(self.rows.len()).ok()?)?;
        (end < self.counts.total).then_some(end)
    }

    pub fn valid(&self, at: i64) -> bool {
        let c = self.counts;
        if !id(&self.job)
            || at <= 0
            || self.order_expires_ms <= 0
            || self.from >= c.total
            || self.rows.len() != (c.total - self.from).min(PAGE) as usize
            || !(1..=MAX_DEVICES).contains(&self.targets.len())
            || !self.targets.iter().all(Target::valid)
            || !self.targets.windows(2).all(|w| w[0].id < w[1].id)
            || c.open
                .checked_add(c.held)
                .and_then(|x| x.checked_add(c.pending_audit))
                .and_then(|x| x.checked_add(c.audit_expired))
                .and_then(|x| x.checked_add(c.exhausted))
                != Some(c.total)
        {
            return false;
        }
        let mut seen = Totals::default();
        for (i, row) in self.rows.iter().enumerate() {
            if row.shard != self.from + i as u32 || !row.valid(self, at) {
                return false;
            }
            match row.phase {
                Phase::Waiting | Phase::Retry => seen.open += 1,
                Phase::Assigned | Phase::StartReported | Phase::AwaitingReturn => seen.held += 1,
                Phase::PendingAudit => seen.pending_audit += 1,
                Phase::AuditExpired => seen.audit_expired += 1,
                Phase::Exhausted => seen.exhausted += 1,
            }
        }
        seen.open <= c.open
            && seen.held <= c.held
            && seen.pending_audit <= c.pending_audit
            && seen.audit_expired <= c.audit_expired
            && seen.exhausted <= c.exhausted
    }
}

impl Row {
    fn valid(&self, p: &Page, now: i64) -> bool {
        let Some(r) = &self.last else {
            return self.phase == Phase::Waiting;
        };
        if r.attempt == 0
            || !p.targets.contains(&r.device)
            || !(1..=now).contains(&r.assigned_ms)
            || r.permit_expires_ms.saturating_sub(r.assigned_ms) > 60_000
            || r.assigned_ms >= r.permit_expires_ms
            || (r.returned.is_none() && r.permit_expires_ms > p.order_expires_ms)
            || r.start.is_some_and(|s| {
                s.started_ms < r.assigned_ms
                    || s.recorded_ms < s.started_ms
                    || s.recorded_ms >= r.permit_expires_ms
                    || s.recorded_ms > now
            })
        {
            return false;
        }
        if let Some(t) = r.returned {
            let after = r.start.map_or(r.assigned_ms, |s| s.recorded_ms);
            if r.stop_requested
                || !t.deadline_matches(self.phase, now)
                || !(after..=now).contains(&t.recorded_ms)
                || (r.start.is_some() && t.ending == Ending::NoStart)
            {
                return false;
            }
            return match self.phase {
                Phase::PendingAudit | Phase::AuditExpired => {
                    r.start.is_some()
                        && t.ending == Ending::Finished
                        && t.recorded_ms < r.permit_expires_ms
                }
                Phase::Retry | Phase::Exhausted => true,
                _ => false,
            };
        }
        let expected = if r.stop_requested || now >= r.permit_expires_ms {
            Phase::AwaitingReturn
        } else if r.start.is_some() {
            Phase::StartReported
        } else {
            Phase::Assigned
        };
        self.phase == expected
    }
}

impl Observation {
    pub fn recent_capacity(&self, now_ms: i64) -> bool {
        matches!(
            self.data,
            Readout::Capacity { .. } | Readout::Capabilities { .. }
        ) && self.observed_at_ms > 0
            && (0..Preflight::TTL_SECONDS * 1000)
                .contains(&now_ms.saturating_sub(self.observed_at_ms))
    }

    pub fn answers(&self, owner: &Account, query: &Inspect) -> bool {
        let at = self.observed_at_ms;
        self.version == 1
            && at > 0
            && owner.valid()
            && self.owner == *owner
            && query.valid()
            && match (&self.data, query) {
                (
                    Readout::Capabilities {
                        capacity_version: 1,
                        managed_submission: false,
                        managed_intake: false,
                    },
                    Inspect::Capabilities {},
                ) => true,
                (Readout::Capacity { report }, Inspect::Capacity { query }) => {
                    report.answers(owner, query)
                }
                (
                    Readout::Stop {
                        request_id,
                        revision,
                        counts,
                    },
                    Inspect::Stop { request_id: id },
                ) => request_id == id && *revision > 0 && counts.consistent(),
                (Readout::Status { page }, Inspect::Status { job, from }) => {
                    &page.job == job && page.from == *from && page.valid(at)
                }
                (Readout::Inventory { devices }, Inspect::Inventory) => {
                    Inventory::valid_devices(owner, devices)
                }
                _ => false,
            }
    }
}
