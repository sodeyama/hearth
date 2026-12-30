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

pub(in crate::agent) fn text(v: &Value) -> Option<String> {
    let headline = match v["mode"].as_str()? {
        "off" => return Some("Sharing is off. No observation is available.".into()),
        "snapshot" => progress(v, false)?,
        "live" => progress(v, true)?,
        "stop_snapshot" => stop(v)?,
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
