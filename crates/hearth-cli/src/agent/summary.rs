use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use chrono::Utc;
use clap::Args;
use hearth_client::api::JobStatus;
use hearth_client::auth::sha256_hex;
use hearth_core::{EscrowStatus, names::is_lower_hex};
use serde::{Deserialize, Serialize};

use crate::machine::{self, Failure};
use crate::remote::Connection;

const TTL: i64 = 15 * 60;

#[derive(Debug, Args)]
pub struct Handoff {
    #[command(flatten)]
    connection: Connection,
    #[arg(long, help = "One of your job IDs.")]
    job: String,
    #[arg(
        long,
        help = "New file for a 15-minute summary. Give a copy only to the intended reader."
    )]
    out: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Summary {
    version: u8,
    pub observed_at: i64,
    pub expires_at: i64,
    pub job: Job,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Job {
    pub job_id: String,
    total: u32,
    open: u32,
    verified: u32,
    audited: u32,
    failed: u32,
    doubtful: u32,
    closed: bool,
    cancelled: bool,
    artifact_ready: bool,
    next: Next,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Next {
    Wait,
    OwnerReview,
    ReportPublication,
    Done,
}

impl Job {
    pub fn cursor(&self) -> String {
        sha256_hex(&serde_json::to_vec(self).expect("bounded scalar fields"))[..32].to_owned()
    }

    fn current(j: &JobStatus) -> Result<Self, Failure> {
        let c = j.shards;
        let ready = j.artifact_sha256.is_some();
        let next = match j.escrow.status {
            _ if c.failed > 0 || c.doubtful > 0 || j.escrow.problem.is_some() => Next::OwnerReview,
            EscrowStatus::Locked if ready && j.escrow.claim.is_none() => Next::ReportPublication,
            EscrowStatus::Locked => Next::Wait,
            EscrowStatus::Forfeited => Next::OwnerReview,
            _ => Next::Done,
        };
        let mut token = [0u8; 16];
        getrandom::fill(&mut token).map_err(|_| Failure::Offline)?;
        Ok(Self {
            job_id: hex::encode(token),
            total: c.total,
            open: c.open,
            verified: c.verified,
            audited: c.audited,
            failed: c.failed,
            doubtful: c.doubtful,
            closed: j.closed_at.is_some(),
            cancelled: j.cancelled,
            artifact_ready: ready,
            next,
        })
    }

    fn valid(&self) -> bool {
        is_lower_hex(&self.job_id, 32)
            && self.total > 0
            && self.audited <= self.verified
            && self.doubtful <= self.verified
            && self
                .open
                .checked_add(self.verified)
                .and_then(|v| v.checked_add(self.failed))
                == Some(self.total)
            && (!self.artifact_ready || (self.closed && self.verified > 0))
    }
}

impl Summary {
    fn check(&self, now: i64) -> bool {
        self.version == 1
            && self.observed_at <= now
            && now < self.expires_at
            && self.expires_at.saturating_sub(self.observed_at) <= TTL
            && self.job.valid()
    }

    pub fn read(path: &Path) -> Result<Self, Failure> {
        let err = Failure::Unavailable;
        if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
            return Err(err);
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(|_| err)?
            .take(4097)
            .read_to_end(&mut bytes)
            .map_err(|_| err)?;
        if bytes.len() > 4096 {
            return Err(err);
        }
        let summary: Self = serde_json::from_slice(&bytes).map_err(|_| err)?;
        if !summary.check(Utc::now().timestamp()) {
            return Err(err);
        }
        Ok(summary)
    }

    fn write(&self, path: &Path) -> Result<(), Failure> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path).map_err(|_| Failure::Input)?;
        serde_json::to_writer(&mut file, self).map_err(|_| Failure::Input)?;
        file.write_all(b"\n").map_err(|_| Failure::Input)
    }
}

impl Handoff {
    fn export(&self) -> Result<(), Failure> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Failure::Offline)?;
        let source = rt.block_on(async {
            let client = self.connection.open().map_err(|_| Failure::Unavailable)?;
            machine::bounded(client.own_job(&self.job)).await
        })?;
        let observed_at = Utc::now().timestamp();
        Summary {
            version: 1,
            observed_at,
            expires_at: observed_at + TTL,
            job: Job::current(&source)?,
        }
        .write(&self.out)
    }

    pub fn run(self) -> ExitCode {
        match self.export() {
            Ok(()) => {
                eprintln!("Exported one snapshot. Keep it private. Copies cannot be recalled.");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Handoff failed ({})", e.code());
                ExitCode::FAILURE
            }
        }
    }
}
