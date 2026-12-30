use super::error::{Fault, Result};
use super::schema::Role;
use super::settings::Profile;
use hearth_daemon::RunnerKind;
use serde_json::{Value, json};
use std::path::Path;

fn missing(p: &Profile, keys: &[&'static str]) -> Vec<&'static str> {
    keys.iter()
        .copied()
        .filter(|k| {
            let v = p.get(k);
            v.is_null() || v.as_array().is_some_and(Vec::is_empty)
        })
        .collect()
}

fn reference(p: &Profile, key: &str) -> &'static str {
    let value = p.get(key);
    let Some(name) = value.as_str() else {
        return "not_configured";
    };
    let Ok(file) = std::fs::symlink_metadata(Path::new(name)) else {
        return "unavailable";
    };
    if !file.is_file() || file.len() > 65536 {
        return "invalid";
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::fs::MetadataExt;
        if file.uid() != rustix::process::geteuid().as_raw()
            || file.mode() & 0o077 != 0
            || file.nlink() != 1
        {
            return "unsafe";
        }
    }
    "present_unverified"
}

fn managed_execution(p: &Profile) -> Result<Value> {
    let mode = p.get("worker.reservation");
    let handoff = match mode.as_str() {
        Some("dedicated") => "not_applicable",
        Some("external") => "unverified",
        Some("unconfigured") => "unconfigured",
        _ => return Err(Fault::InvalidResponse),
    };
    Ok(json!({
        "reservation":mode,
        "supported":false,
        "exclusive_pool":"unverified",
        "wake_fence":"unverified",
        "shutdown_bound_ms":null,
        "handoff":handoff,
    }))
}

pub fn checks(p: &Profile, role: Option<Role>) -> Result<Vec<Value>> {
    if role.is_some_and(|r| !p.roles.contains(&r)) {
        return Err(Fault::Input("role"));
    }
    let mut checks = vec![];
    for r in &p.roles {
        if role.is_some_and(|requested| *r != requested) {
            continue;
        }
        let mut check = match r {
            Role::Console => {
                let credential = reference(p, "console.identity");
                let present = credential == "present_unverified";
                let display = p.roles.len() == 1
                    && p.get("console.identity").is_null()
                    && p.get("console.inbox").is_null()
                    && p.get("console.broker_key").is_string()
                    && p.get("console.broker")
                        .as_str()
                        .is_some_and(hearth_client::control::endpoint);
                json!({
                    "credential":credential,"missing":if display{vec![]}else{missing(p,&["console.identity"])},
                    "state":if present{"membership_unverified"}else if display{"display_configured"}else{"unbound"},
                    "can_prepare_display":display,
                    "next_action":if present{"verify_membership"}else if display{"verify_display_grant"}else{"configure_member_identity"},
                    "membership":null,
                    "broker_key_pinned":p.get("console.broker_key").is_string(),
                    "refresh_secs":p.get("console.refresh_secs"),"start_page":p.get("console.start_page")
                })
            }
            Role::Controller => {
                let missing = missing(p, &["controller.domain"]);
                json!({
                    "state":if missing.is_empty(){"configured"}else{"incomplete"},
                    "next_action":if missing.is_empty(){"review_service_plan"}else{"configure_guild_domain"},
                    "missing":missing,"gpu_required":false,"service_running":null,
                    "device_control_requested":p.get("controller.device_control"),
                    "approved_runtimes":p.get("controller.approved_runtimes").as_array().map(Vec::len),
                    "autostart_requested":p.get("controller.autostart")
                })
            }
            Role::Worker => {
                let required = missing(
                    p,
                    &[
                        "worker.vram_gb",
                        "worker.runtimes",
                        "worker.primitives",
                        "worker.recipients",
                        "worker.schedule",
                        "worker.memory_budget_mib",
                    ],
                );
                let runners = p.get("worker.runtimes");
                let support=runners.as_array().ok_or(Fault::InvalidResponse)?.iter().map(|row|{
                    let kind:RunnerKind=serde_json::from_value(row["runner"].clone()).map_err(|_|Fault::InvalidResponse)?;
                    let platform=match kind{
                        RunnerKind::DryRun=>true,
                        RunnerKind::MlxLm=>cfg!(all(target_os="macos",target_arch="aarch64")),
                        RunnerKind::Vllm=>cfg!(target_os="linux"),
                    };
                    Ok(json!({"runner":kind,"platform_eligible":platform,"installed":null,"gpu_verified":false}))
                }).collect::<Result<Vec<_>>>()?;
                let mut blockers = vec!["device_not_enrolled", "sharing_off"];
                if p.get("worker.daily_minutes") == 0 {
                    blockers.push("zero_daily_allowance")
                }
                if p.get("worker.slots") != 1 {
                    blockers.push("multiple_slots_unsupported")
                }
                if p.get("worker.reservation") != "dedicated" {
                    blockers.push("reservation_unverified")
                }
                if support.iter().any(|s| s["platform_eligible"] != true) {
                    blockers.push("unsupported_runtime")
                }
                json!({
                    "state":if required.is_empty(){"pairing_required"}else{"incomplete"},
                    "managed_execution":managed_execution(p)?,
                    "missing":required,"blocked_by":blockers,"intake":"off","service_running":null,
                    "autostart_requested":p.get("worker.autostart"),
                    "legacy_credential":reference(p,"worker.identity"),"runtimes":support,
                    "next_action":if required.is_empty(){"prepare_device_proof"}else{"configure_worker_restrictions"}
                })
            }
        };
        check["role"] = json!(r);
        checks.push(check)
    }
    Ok(checks)
}

pub fn observations(
    db: &rusqlite::Connection,
    name: &str,
    revision: u32,
    now: i64,
    checks: &mut [Value],
) -> Result<bool> {
    let mut confirmed = false;
    for row in checks {
        let role = match row["role"].as_str() {
            Some("controller") => Role::Controller,
            Some("worker") => Role::Worker,
            _ => continue,
        };
        let state = super::supervisor::status(db, name, role, now)?;
        if state["revision"] != revision {
            return Err(Fault::Conflict);
        }
        if role == Role::Worker {
            if let Some(e) = super::enrollment::latest(db, name)? {
                let stale = super::store::load(db, name, None)?.1.get("worker.broker") != e.url;
                row["device"] = e.summary_at(now);
                if stale {
                    row["device"]["recent_reply"] = false.into();
                }
                row["device"]["endpoint_changed"] = stale.into();
                let (phase, next) = if stale {
                    ("target_changed", "review_broker_binding")
                } else {
                    match e.state.as_str() {
                        "confirmed" => ("control_only", "monitor_reports"),
                        "revoked" => ("revoked", "review_replacement"),
                        _ if e.pairing.expires <= now => {
                            ("proof_expired", "reconcile_before_renewal")
                        }
                        _ => ("confirmation_pending", "confirm_and_sync"),
                    }
                };
                row["state"] = phase.into();
                row["next_action"] = next.into();
                let blockers = row["blocked_by"]
                    .as_array_mut()
                    .ok_or(Fault::InvalidResponse)?;
                blockers.retain(|v| v != "device_not_enrolled");
                blockers.push(json!(if phase == "control_only" {
                    "execution_unsupported"
                } else {
                    phase
                }));
            } else {
                row["device"] = json!({"state":"not_enrolled"});
            }
        }
        row["service_running"] = state["running"].clone();
        row["restart_required"] = state["restart_required"].clone();
        confirmed |= state["running"].is_boolean();
        if role == Role::Controller && state["running"] == true {
            if state["restart_required"] == true {
                row["state"] = "restart_required".into();
                row["next_action"] = "review_controller_restart".into();
            } else {
                row["state"] = "serving".into();
                row["next_action"] = "monitor_controller".into();
            }
        } else if state["phase"] == "failed" || state["phase"] == "stale" {
            row["next_action"] = "inspect_service".into();
        }
        if role == Role::Worker && state["slot"]["emergency_locked"] == true {
            row["blocked_by"]
                .as_array_mut()
                .ok_or(Fault::InvalidResponse)?
                .push(json!("emergency_locked"));
        }
        row["supervisor"] = state;
    }
    Ok(confirmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_input_is_never_a_ready_role() {
        let p = Profile {
            roles: [Role::Controller, Role::Console, Role::Worker].into(),
            ..Default::default()
        };
        let rows = checks(&p, None).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter()
                .all(|row| !row["missing"].as_array().unwrap().is_empty())
        );
        let worker = &checks(&p, Some(Role::Worker)).unwrap()[0];
        assert_eq!(worker["intake"], "off");
        assert_eq!(worker["service_running"], Value::Null);
        assert!(!worker.to_string().contains("127.0.0.1"));
    }

    #[test]
    fn a_reservation_preference_never_qualifies_a_physical_host() {
        let mut p = Profile {
            roles: [Role::Controller, Role::Worker].into(),
            ..Default::default()
        };
        for (mode, handoff) in [
            ("unconfigured", "unconfigured"),
            ("external", "unverified"),
            ("dedicated", "not_applicable"),
        ] {
            p.settings.insert("worker.reservation".into(), mode.into());
            let rows = checks(&p, Some(Role::Worker)).unwrap();
            let worker = &rows[0];
            assert_eq!(worker["intake"], "off");
            let reasons = worker["blocked_by"].as_array().unwrap();
            assert_eq!(
                reasons.iter().any(|v| v == "reservation_unverified"),
                mode != "dedicated"
            );
            assert_eq!(
                worker["managed_execution"],
                json!({
                    "reservation":mode, "handoff":handoff, "supported":false,
                    "exclusive_pool":"unverified", "wake_fence":"unverified", "shutdown_bound_ms":null,
                })
            );
        }
        assert!(
            checks(&p, Some(Role::Controller)).unwrap()[0]
                .get("managed_execution")
                .is_none()
        );
        p.settings
            .insert("worker.reservation".into(), "other".into());
        assert!(checks(&p, Some(Role::Worker)).is_err());
    }
}
