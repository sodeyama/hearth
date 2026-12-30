mod brief;
mod decision;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod live;
pub mod mcp;
pub(crate) mod planning;
mod stop;
mod summary;

use std::io::{self, BufRead};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::machine::Failure;
use summary::Summary;

pub use summary::Handoff;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use summary::projection;
pub(crate) use summary::{managed_handoff, stop_handoff};

#[derive(Debug, Args)]
pub struct Source {
    #[arg(
        long,
        help = "Choose one read from the grant. No stdin request for agent, one no-argument tool for MCP."
    )]
    brief: bool,
    #[arg(
        long,
        help = "A summary explicitly exported for this reader. No broker access."
    )]
    summary: Option<PathBuf>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[arg(
        long,
        requires = "owner_uid",
        conflicts_with = "summary",
        help = "An active owner-approved local progress socket."
    )]
    socket: Option<PathBuf>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[arg(
        long,
        requires = "socket",
        help = "Expected user ID of the owner. Requires a separate account."
    )]
    owner_uid: Option<u32>,
}

#[derive(Debug, Args)]
pub struct Agent {
    #[command(flatten)]
    source: Source,
    #[arg(
        long,
        required_unless_present = "brief",
        help = "Return JSON. Read one restricted request from stdin unless --brief is set."
    )]
    json: bool,
}

const MAX_REQUEST: u64 = 16 * 1024;

#[derive(Debug, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
enum Request {
    #[serde(rename = "hearth_capabilities")]
    Capabilities {},
    #[serde(rename = "hearth_get_stop")]
    GetStop {},
    #[serde(rename = "hearth_get_setup")]
    GetSetup {},
    #[serde(rename = "hearth_get_capacity")]
    GetCapacity {},
    #[serde(rename = "hearth_prepare")]
    Prepare { template: String },
    #[serde(rename = "hearth_get_draft")]
    Draft { draft_id: String },
    #[serde(rename = "hearth_list_jobs")]
    ListJobs {},
    #[serde(rename = "hearth_get_job")]
    GetJob { job_id: String },
    #[serde(rename = "hearth_changes")]
    Changes { job_id: String, cursor: String },
}

impl Source {
    fn snapshot(&self) -> Result<Option<Summary>, Failure> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(path) = &self.socket {
            return live::get(path, self.owner_uid.ok_or(Failure::Unavailable)?).map(Some);
        }
        self.summary.as_deref().map(Summary::read).transpose()
    }
}

impl Request {
    fn respond(self, summary: Option<&Summary>) -> Result<Value, Failure> {
        let Some(summary) = summary else {
            return match self {
                Self::Capabilities {} => {
                    Ok(json!({"ok":true,"mode":"off","tools":["hearth_capabilities"]}))
                }
                _ => Err(Failure::Unavailable),
            };
        };
        if let Some(plan) = &summary.planning {
            return plan.respond(self, summary);
        }
        if let Some(stop) = &summary.stop {
            return stop.respond(self, summary);
        }
        if let Some(result) = summary
            .decision
            .as_ref()
            .and_then(|d| d.response(&self, summary))
        {
            return Ok(result);
        }
        if let Some(p) = &summary.proposal {
            match self {
                Self::Capabilities {} => {
                    return Ok(json!({
                        "ok":true,"mode":"proposal","template":p.template,"expires_at":summary.expires_at,
                        "tools":["hearth_capabilities","hearth_prepare","hearth_get_draft"]
                    }));
                }
                Self::Prepare { template } if template == p.template => (),
                Self::Draft { draft_id } if draft_id == p.draft_id => (),
                _ => return Err(Failure::Unavailable),
            }
            return Ok(json!({
                "ok":true,"mode":"proposal","draft_id":p.draft_id,"state":"needs_owner",
                "submitted":false,"scope":"home_only","shards":p.shards,
                "estimated_ncu":p.estimated_ncu,"escrow_ncu":null,"extra_scoring_possible":true,
                "observed_at":summary.observed_at,"expires_at":summary.expires_at
            }));
        }
        let job = summary.job.as_ref().ok_or(Failure::Unavailable)?;
        let rev = job.cursor();
        let mut response = match self {
            Self::Capabilities {} => {
                let mode = if summary.live { "live" } else { "snapshot" };
                json!({"mode":mode,"tools":["hearth_capabilities","hearth_list_jobs","hearth_get_job","hearth_changes"]})
            }
            Self::ListJobs {} => json!({"jobs":[job],"cursor":rev}),
            Self::GetJob { job_id } if job_id == job.job_id => {
                json!({"job":job,"cursor":rev})
            }
            Self::Changes { job_id, cursor }
                if job_id == job.job_id && hearth_core::names::is_lower_hex(&cursor, 32) =>
            {
                if cursor == rev {
                    json!({"changed":false,"cursor":rev})
                } else {
                    json!({"changed":true,"cursor":rev,"job":job})
                }
            }
            _ => return Err(Failure::Unavailable),
        };
        response["ok"] = true.into();
        response["observed_at"] = summary.observed_at.into();
        response["expires_at"] = summary.expires_at.into();
        Ok(response)
    }
}

fn request(input: impl BufRead) -> Result<Request, Failure> {
    let mut data = Vec::new();
    input
        .take(MAX_REQUEST + 1)
        .read_until(b'\n', &mut data)
        .map_err(|_| Failure::Input)?;
    if data.len() as u64 > MAX_REQUEST {
        return Err(Failure::Input);
    }
    serde_json::from_slice(&data).map_err(|_| Failure::Input)
}

pub fn run(opts: Agent) -> ExitCode {
    let result = if opts.source.brief {
        opts.source.snapshot().and_then(|v| brief::read(v.as_ref()))
    } else {
        request(io::stdin().lock()).and_then(|r| r.respond(opts.source.snapshot()?.as_ref()))
    };
    match result {
        Ok(v) if opts.source.brief && !opts.json => brief::print(&v),
        Ok(v) => crate::machine::result(v),
        Err(e) => e.exit(),
    }
}
