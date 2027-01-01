use super::*;
use chrono::{DateTime, SecondsFormat, Utc};
use std::io::Write;

fn time(value: &Value) -> Option<String> {
    Some(
        DateTime::<Utc>::from_timestamp(value.as_i64()?, 0)?
            .to_rfc3339_opts(SecondsFormat::Secs, true),
    )
}

fn progress(v: &Value, live: bool) -> Option<String> {
    let job = &v["jobs"][0];
    let source = if live {
        "Live progress"
    } else {
        "Progress snapshot"
    };
    let state = if job["cancelled"].as_bool()? {
        "Cancelled"
    } else if job["closed"].as_bool()? {
        "Closed"
    } else {
        "Open"
    };
    let next = match job["next"].as_str()? {
        "wait" => "Wait for the next observation.",
        "owner_review" => "The owner needs to review this job.",
        "report_publication" => "The owner needs to report publication.",
        "done" => "No further action requested.",
        _ => return None,
    };
    Some(format!(
        "{source}. {state}.\n{} of {} shards verified. {} audited.\n{} open, {} failed, {} doubtful. {}\n{next}",
        job["verified"].as_u64()?,
        job["total"].as_u64()?,
        job["audited"].as_u64()?,
        job["open"].as_u64()?,
        job["failed"].as_u64()?,
        job["doubtful"].as_u64()?,
        if job["artifact_ready"].as_bool()? {
            "Artifact ready."
        } else {
            "Artifact pending."
        },
    ))
}

fn stop(v: &Value) -> Option<String> {
    let c = &v["stop_counts"];
    Some(format!(
        "Stop snapshot for {} devices. Intake closed on {}.\nStopped or idle on {}, including {} idle. Returns confirmed on {}.\nInterruption pending on {}. Exit unconfirmed on {}.",
        c["total"].as_u64()?,
        c["intake_closed"].as_u64()?,
        c["execution_confirmed"].as_u64()?,
        c["idle"].as_u64()?,
        c["handback_confirmed"].as_u64()?,
        c["interruption_pending"].as_u64()?,
        c["exit_unconfirmed"].as_u64()?,
    ))
}

fn setup(v: &Value) -> Option<String> {
    let mut lines = vec!["Offline setup check. No changes or GPU intake.".to_owned()];
    if v["guidance"]["source"] == "profile" {
        for (role, gaps) in v["guidance"]["roles"].as_object()? {
            let gaps = gaps
                .as_array()?
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()?;
            let detail = if gaps.is_empty() {
                "review service plan".into()
            } else {
                gaps.join(", ").replace('_', " ")
            };
            lines.push(format!("{role} · {detail}"));
        }
    }
    lines.push(
        match v["next_action"].as_str()? {
            "check_local_profiles" => "Compatible CLI. Check the local profiles.",
            "update_cli" => "Setup guidance unavailable on this build. Update the CLI.",
            "plan_setup" => "Missing profile. Prepare a setup plan.",
            "review_role_requirements" => "Review each role before applying a separate plan.",
            _ => return None,
        }
        .into(),
    );
    Some(lines.join("\n"))
}

pub(in crate::agent) fn text(v: &Value) -> Option<String> {
    let headline = match v["mode"].as_str()? {
        "off" => return Some("Sharing is off. No observation is available.".into()),
        "snapshot" => progress(v, false)?,
        "managed_progress" => {
            let job = &v["jobs"][0];
            let next = match job["next"].as_str()? {
                "owner_review" => "Ask the owner to review the job.",
                "await_audit" => "Wait for independent audit.",
                "wait" => "Wait for progress.",
                _ => return None,
            };
            let order = if job["order_expired"].as_bool()? {
                "Order expired. "
            } else {
                ""
            };
            let expired = match job.get("audit_expired") {
                Some(n) => format!("{} unverified after audit expiry. ", n.as_u64()?),
                None => String::new(),
            };
            format!(
                "Private job snapshot. {} of {} shards received, {} awaiting independent audit.\n{} queued, {} held, {} exhausted. Current GPU use unknown.\n{expired}0 verified. No settlement, publication or artifact. {order}{next}",
                job["received"].as_u64()?,
                job["total"].as_u64()?,
                job["pending_audit"].as_u64()?,
                job["queued"].as_u64()?,
                job["held"].as_u64()?,
                job["exhausted"].as_u64()?
            )
        }
        "live" => progress(v, true)?,
        "stop_snapshot" => stop(v)?,
        "setup_snapshot" => setup(v)?,
        "capacity_snapshot" => {
            let c = &v["capacity"];
            let count = c["selected"].as_u64()?;
            let mut detail = vec![];
            for (reason, n) in c["reasons"].as_object()? {
                detail.push(format!("{} {}", n.as_u64()?, reason.replace('_', " ")));
            }
            if count == 0 {
                detail.push("No devices selected.".into());
            }
            format!(
                "Capacity snapshot. {count} selected. 0 confirmed free slots. No reservation. Exit and return unknown.\n{}",
                detail.join(" · ")
            )
        }
        "managed_proposal" => format!(
            "Private proposal for owner review. No submission, reservation or charge.\n{} devices selected. {} shards, {} rollouts. At most {} concurrent slots.\n{} NCU estimated. Generation {} and audits {}. Extra scoring may cost more.\nDuration, budget and bond unknown.",
            v["selected_devices"].as_u64()?,
            v["shards"].as_u64()?,
            v["generation_rollouts"].as_u64()?,
            v["max_parallel_slots"].as_u64()?,
            v["estimated_ncu"].as_f64()?,
            v["generation_ncu"].as_f64()?,
            v["audit_ncu"].as_f64()?
        ),
        "proposal" => format!(
            "Proposal awaiting owner review. No submission recorded.\n{} shards at an estimated {} NCU. Extra scoring may cost more.",
            v["shards"].as_u64()?,
            v["estimated_ncu"].as_f64()?
        ),
        "decision" => match v["state"].as_str()? {
            "uncertain" => {
                "Submission uncertain. Ask the owner to check the original job before any retry."
            }
            "rejected" => "The owner rejected the proposal. No submission recorded.",
            "expired" => "The proposal expired. No submission recorded.",
            "submitted" => "The owner submitted the proposal.",
            _ => return None,
        }
        .into(),
        _ => return None,
    };
    Some(format!(
        "{headline}\nObserved {}. Expires {}.",
        time(&v["observed_at"])?,
        time(&v["expires_at"])?
    ))
}

pub(in crate::agent) fn print(value: &Value) -> ExitCode {
    let Some(display) = text(value) else {
        return Failure::InvalidResponse.exit();
    };
    match writeln!(io::stdout().lock(), "{display}") {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
