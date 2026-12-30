use super::*;
use hearth_cli::setup::{diagnose, operation, roots, schema::Role, store};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Gap {
    GuildDomain,
    ApprovedRuntimes,
    DeviceControlOff,
    MemberIdentity,
    VerifyMembership,
    ControllerPin,
    DisplayOnly,
    MemoryBudget,
    DeviceMemory,
    Runtimes,
    Recipients,
    Schedule,
    Primitives,
    UnsupportedRuntime,
    DailyAllowance,
    SingleSlotRequired,
    ExecutionEnrollmentRequired,
    HostUnverified,
    SharingOff,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Guidance {
    Catalog { compatible: bool },
    MissingProfile {},
    Profile { roles: BTreeMap<Role, Vec<Gap>> },
}

impl Guidance {
    pub(super) fn next(&self) -> &'static str {
        match self {
            Self::Catalog { compatible: false } => "update_cli",
            Self::Catalog { compatible: true } => "check_local_profiles",
            Self::MissingProfile {} => "plan_setup",
            Self::Profile { .. } => "review_role_requirements",
        }
    }

    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Profile { roles } => {
                !roles.is_empty()
                    && roles.iter().all(|(role, items)| {
                        items.windows(2).all(|w| w[0] < w[1])
                            && items.iter().all(|g| g.role() == *role)
                            && (*role != Role::Worker
                                || [Gap::SharingOff, Gap::HostUnverified]
                                    .iter()
                                    .all(|g| items.contains(g)))
                    })
            }
            _ => true,
        }
    }
}

impl Gap {
    fn role(self) -> Role {
        use Gap::*;
        match self {
            GuildDomain | ApprovedRuntimes | DeviceControlOff => Role::Controller,
            MemberIdentity | VerifyMembership | ControllerPin | DisplayOnly => Role::Console,
            _ => Role::Worker,
        }
    }
}

fn project(role: Role, row: &Value) -> Result<Vec<Gap>, Failure> {
    use Gap::*;
    let mut gaps = Vec::new();
    let mut add = |condition, gap| {
        if condition {
            gaps.push(gap)
        }
    };
    match role {
        Role::Controller => {
            add(row["state"] != "configured", GuildDomain);
            add(
                row["approved_runtimes"].as_u64().unwrap_or_default() == 0,
                ApprovedRuntimes,
            );
            add(row["device_control_requested"] != true, DeviceControlOff);
        }
        Role::Console => {
            add(row["broker_key_pinned"] != true, ControllerPin);
            let identity = match row["state"].as_str() {
                Some("membership_unverified") => VerifyMembership,
                Some("display_configured") => DisplayOnly,
                Some("unbound") => MemberIdentity,
                _ => return Err(Failure::InvalidResponse),
            };
            add(true, identity);
        }
        Role::Worker => {
            for x in row["missing"].as_array().ok_or(Failure::InvalidResponse)? {
                add(
                    true,
                    match x.as_str() {
                        Some("worker.memory_budget_mib") => MemoryBudget,
                        Some("worker.vram_gb") => DeviceMemory,
                        Some("worker.runtimes") => Runtimes,
                        Some("worker.recipients") => Recipients,
                        Some("worker.schedule") => Schedule,
                        Some("worker.primitives") => Primitives,
                        _ => return Err(Failure::InvalidResponse),
                    },
                )
            }
            for x in row["blocked_by"]
                .as_array()
                .ok_or(Failure::InvalidResponse)?
            {
                add(
                    true,
                    match x.as_str() {
                        Some("device_not_enrolled") => ExecutionEnrollmentRequired,
                        Some("zero_daily_allowance") => DailyAllowance,
                        Some("sharing_off") => SharingOff,
                        Some("multiple_slots_unsupported") => SingleSlotRequired,
                        Some("unsupported_runtime") => UnsupportedRuntime,
                        Some("reservation_unverified") => HostUnverified,
                        _ => return Err(Failure::InvalidResponse),
                    },
                )
            }
            add(
                row["managed_execution"]["supported"] != true,
                HostUnverified,
            );
        }
    }
    gaps.sort_unstable();
    gaps.dedup();
    Ok(gaps)
}

fn local(name: &str) -> Result<Guidance, Failure> {
    if !store::name_ok(name) {
        return Err(Failure::Input);
    }
    let root = store::home().map_err(|_| Failure::Unavailable)?;
    if !root.try_exists().map_err(|_| Failure::Unavailable)? {
        return Ok(Guidance::MissingProfile {});
    }
    let db = store::Store::open(&root, false).map_err(|_| Failure::Unavailable)?;
    let (rev, p) = store::load(&db.conn, name, None).map_err(|_| Failure::Unavailable)?;
    if rev == 0 {
        return Ok(Guidance::MissingProfile {});
    }
    roots::isolated(&db.conn, &db.root, name, &p).map_err(|_| Failure::Unavailable)?;
    let profile = p
        .resolved(&roots::base(&db.root, name))
        .map_err(|_| Failure::Unavailable)?;
    let rows = diagnose::checks(&profile, None).map_err(|_| Failure::InvalidResponse)?;
    if p.roles.len() != rows.len() {
        return Err(Failure::InvalidResponse);
    }
    let mut roles = BTreeMap::new();
    for (role, row) in p.roles.iter().zip(rows) {
        if row["role"] != role.name() {
            return Err(Failure::InvalidResponse);
        }
        roles.insert(*role, project(*role, &row)?);
    }
    if operation::current(&db, name).ok() != Some((rev, p)) {
        return Err(Failure::Unavailable);
    }
    Ok(Guidance::Profile { roles })
}

fn catalog(path: &Path) -> Result<Guidance, Failure> {
    let raw = draft::limited(path, 2 * 1024 * 1024)?;
    if raw.len() <= 4096
        && raw.replace("\r\n", "\n").trim_end() == include_str!("setup/v010-help.txt").trim_end()
    {
        return Ok(Guidance::Catalog { compatible: false });
    }
    let doc: Value = serde_json::from_str(&raw).map_err(|_| Failure::Input)?;
    let data = &doc["data"];
    if doc["version"] != 1 || doc["ok"] != true || !data["commands"].is_array() {
        return Err(Failure::Input);
    }
    let c = &data["capabilities"];
    Ok(Guidance::Catalog {
        compatible: c["profile_format"] == 1
            && c["worker_diagnostics_version"] == 1
            && c["agent_setup_version"] == 1,
    })
}

pub(crate) fn handoff(
    profile: Option<&str>,
    path: Option<&Path>,
    out: &Path,
) -> Result<i64, Failure> {
    let observed = Utc::now().timestamp();
    let guidance = match (profile, path) {
        (Some(name), None) => local(name)?,
        (None, Some(file)) => catalog(file)?,
        _ => return Err(Failure::Input),
    };
    let expires = observed + draft::TTL;
    Snapshot::save(Content::Setup { guidance }, observed, expires, out)?;
    Ok(expires)
}
