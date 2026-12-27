pub mod mcp;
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

#[derive(Debug, Args)]
pub struct Source {
    #[arg(
        long,
        help = "A summary explicitly exported for this reader. No broker access."
    )]
    summary: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct Agent {
    #[command(flatten)]
    source: Source,
    #[arg(
        long,
        required = true,
        help = "Read one restricted JSON request from stdin."
    )]
    json: bool,
}

const MAX_REQUEST: u64 = 16 * 1024;

#[derive(Debug, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
enum Request {
    #[serde(rename = "hearth_capabilities")]
    Capabilities {},
    #[serde(rename = "hearth_list_jobs")]
    ListJobs {},
    #[serde(rename = "hearth_get_job")]
    GetJob { job_id: String },
    #[serde(rename = "hearth_changes")]
    Changes { job_id: String, cursor: String },
}

impl Source {
    fn snapshot(&self) -> Result<Option<Summary>, Failure> {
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
        let job = &summary.job;
        let rev = job.cursor();
        let mut response = match self {
            Self::Capabilities {} => {
                json!({"mode":"snapshot","tools":["hearth_capabilities","hearth_list_jobs","hearth_get_job","hearth_changes"]})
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
    let result =
        request(io::stdin().lock()).and_then(|r| r.respond(opts.source.snapshot()?.as_ref()));
    match result {
        Ok(v) => crate::machine::result(v),
        Err(e) => e.exit(),
    }
}
