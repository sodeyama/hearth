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

use crate::draft::{Draft, TTL, reference};

#[derive(Debug, Args)]
pub struct Handoff {
    #[command(flatten)]
    pub(crate) connection: Connection,
    #[arg(
        long,
        required_unless_present_any = ["template","review"],
        conflicts_with_all = ["template","review"],
        help = "One of your job IDs."
    )]
    job: Option<String>,
    #[arg(
        long,
        help = "Approve a fixed home-only template for proposal, without submitting."
    )]
    pub(crate) template: Option<PathBuf>,
    #[arg(
        long,
        conflicts_with = "template",
        help = "Export a separate observation of a reviewed proposal by ID."
    )]
    pub(crate) review: Option<String>,
    #[arg(
        long,
        env = "HEARTH_INBOX",
        hide_env_values = true,
        help = "Private member inbox. Never give this directory to a tool."
    )]
    pub(crate) inbox: Option<PathBuf>,
    #[arg(
        long,
        help = "New file for a 15-minute summary. Give a copy only to the intended reader."
    )]
    out: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Summary {
    pub(super) version: u8,
    #[serde(skip)]
    pub live: bool,
    pub observed_at: i64,
    pub expires_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<Job>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Proposal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<super::decision::Decision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<super::stop::Snapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planning: Option<super::planning::Snapshot>,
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

    fn current(j: &JobStatus, job_id: String) -> Self {
        let c = j.shards;
        let ready = j.artifact_sha256.is_some();
        let next = match j.escrow.status {
            _ if c.failed > 0 || c.doubtful > 0 || j.escrow.problem.is_some() => Next::OwnerReview,
            EscrowStatus::Locked if ready && j.escrow.claim.is_none() => Next::ReportPublication,
            EscrowStatus::Locked => Next::Wait,
            EscrowStatus::Forfeited => Next::OwnerReview,
            _ => Next::Done,
        };
        Self {
            job_id,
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
        }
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

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proposal {
    pub template: String,
    pub draft_id: String,
    pub shards: u32,
    pub estimated_ncu: f64,
}

impl Proposal {
    fn valid(&self) -> bool {
        is_lower_hex(&self.template, 32)
            && is_lower_hex(&self.draft_id, 32)
            && self.shards > 0
            && self.estimated_ncu.is_finite()
            && self.estimated_ncu > 0.0
    }
}

impl Summary {
    pub fn grant(&self) -> String {
        if self.planning.is_some() {
            let digest = sha256_hex(&serde_json::to_vec(self).expect("bounded observation"));
            return format!("planning/{digest}");
        }
        if self.stop.is_some() {
            let digest = sha256_hex(&serde_json::to_vec(self).expect("bounded observation"));
            return format!("stop/{digest}");
        }
        if self.decision.is_some() {
            return sha256_hex(&serde_json::to_vec(self).expect("bounded decision"));
        }
        if let Some(job) = &self.job {
            return job.job_id.clone();
        }
        self.proposal
            .as_ref()
            .expect("validated offer")
            .template
            .clone()
    }

    pub(super) fn check(&self, now: i64) -> bool {
        if let Some(snapshot) = &self.planning {
            return self.version == 3
                && self.observed_at <= now
                && now < self.expires_at
                && snapshot.valid(self);
        }
        if let Some(snapshot) = &self.stop {
            return self.version == 2
                && self.observed_at <= now
                && now < self.expires_at
                && snapshot.valid(self);
        }
        self.version == 1
            && self.observed_at <= now
            && now < self.expires_at
            && self.expires_at.saturating_sub(self.observed_at) <= TTL
            && match (&self.job, &self.proposal, &self.decision) {
                (Some(j), None, None) => j.valid(),
                (None, Some(p), None) => p.valid(),
                (job, None, Some(d)) => {
                    d.valid(job.is_some()) && job.as_ref().is_none_or(Job::valid)
                }
                _ => false,
            }
    }

    pub fn read(path: &Path) -> Result<Self, Failure> {
        let text = crate::draft::limited(path, 4096)?;
        Self::decode(text.as_bytes())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, Failure> {
        let summary: Self = serde_json::from_slice(bytes).map_err(|_| Failure::Unavailable)?;
        if summary.planning.is_some() {
            let wire: serde_json::Value =
                serde_json::from_slice(bytes).map_err(|_| Failure::Unavailable)?;
            if ["job", "proposal", "decision", "stop"]
                .iter()
                .any(|field| wire.get(*field).is_some())
            {
                return Err(Failure::Unavailable);
            }
        }
        if !summary.check(Utc::now().timestamp()) {
            return Err(Failure::Unavailable);
        }
        Ok(summary)
    }

    pub(super) fn write(&self, path: &Path) -> Result<(), Failure> {
        let mut bytes = serde_json::to_vec(self).map_err(|_| Failure::Input)?;
        bytes.push(b'\n');
        if bytes.len() > 4096 {
            return Err(Failure::InvalidResponse);
        }
        crate::draft::exclusive(path, &bytes).map_err(|_| Failure::Input)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn projection(
    source: &JobStatus,
    alias: &str,
    observed_at: i64,
    expires_at: i64,
) -> Option<Vec<u8>> {
    let summary = Summary {
        version: 1,
        stop: None,
        planning: None,
        live: true,
        observed_at,
        expires_at,
        job: Some(Job::current(source, alias.to_owned())),
        proposal: None,
        decision: None,
    };
    if !summary.check(Utc::now().timestamp()) {
        return None;
    }
    serde_json::to_vec(&summary).ok()
}

pub(crate) fn stop_handoff(
    counts: hearth_client::managed::Counts,
    observed: i64,
    out: &Path,
) -> Result<i64, Failure> {
    let now = Utc::now().timestamp_millis();
    if observed <= 0 || now.abs_diff(observed) > 10_000 || !counts.consistent() {
        return Err(Failure::InvalidResponse);
    }
    let observed_at = now.min(observed).div_euclid(1000);
    let expires_at = observed_at + 60;
    let snapshot = Summary {
        version: 2,
        live: false,
        observed_at,
        expires_at,
        job: None,
        proposal: None,
        decision: None,
        planning: None,
        stop: Some(super::stop::Snapshot {
            reference: reference()?,
            counts,
        }),
    };
    if !snapshot.check(now.div_euclid(1000)) {
        return Err(Failure::InvalidResponse);
    }
    snapshot.write(out)?;
    Ok(expires_at)
}

pub(super) fn observed_second(
    page: &hearth_client::managed::view::Page,
    observed: i64,
    now: i64,
) -> Result<i64, Failure> {
    if !page.valid(observed) || now.abs_diff(observed) > 10_000 {
        return Err(Failure::Unavailable);
    }
    Ok(now.min(observed).div_euclid(1000))
}

pub(crate) fn managed_handoff(
    page: &hearth_client::managed::view::Page,
    observed: i64,
    out: &Path,
) -> Result<i64, Failure> {
    let now_ms = Utc::now().timestamp_millis();
    let observed_at = observed_second(page, observed, now_ms)?;
    let now = now_ms.div_euclid(1000);
    let expires_at = observed_at + TTL;
    let counts = page.counts;
    let failed = counts.exhausted + counts.audit_expired;
    let job = Job {
        job_id: reference()?,
        total: counts.total,
        open: counts.total - failed,
        verified: 0,
        audited: 0,
        failed,
        doubtful: 0,
        closed: false,
        cancelled: false,
        artifact_ready: false,
        next: if failed > 0
            || (observed >= page.order_expires_ms && (counts.open > 0 || counts.held > 0))
        {
            Next::OwnerReview
        } else {
            Next::Wait
        },
    };
    let summary = Summary {
        version: 1,
        stop: None,
        planning: None,
        live: false,
        observed_at,
        expires_at,
        job: Some(job),
        proposal: None,
        decision: None,
    };
    if !summary.check(now) {
        return Err(Failure::InvalidResponse);
    }
    summary.write(out)?;
    Ok(expires_at)
}

impl Handoff {
    fn export(&self) -> Result<(), Failure> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Failure::Offline)?;
        let _guard = rt.enter();
        let client = self.connection.open().map_err(|_| Failure::Unavailable)?;
        if let Some(job) = &self.job {
            let current = rt.block_on(machine::bounded(client.own_job(job)))?;
            if !self.connection.still_current(&client) {
                return Err(Failure::Unavailable);
            }
            let observed_at = Utc::now().timestamp();
            return Summary {
                version: 1,
                stop: None,
                planning: None,
                live: false,
                observed_at,
                expires_at: observed_at + TTL,
                job: Some(Job::current(&current, reference()?)),
                proposal: None,
                decision: None,
            }
            .write(&self.out);
        }
        let dir = self.inbox.as_deref().ok_or(Failure::Input)?;
        let jobs = rt.block_on(machine::bounded(client.own_jobs()))?;
        if !self.connection.still_current(&client) {
            return Err(Failure::Unavailable);
        }
        let observed_at = Utc::now().timestamp();
        if let Some(id) = &self.review {
            let (decision, job) =
                super::decision::Decision::read(dir, id, &self.connection, &client, &jobs)?;
            let job = match job {
                Some(j) => Some(Job::current(j, reference()?)),
                None => None,
            };
            return Summary {
                version: 1,
                stop: None,
                planning: None,
                live: false,
                observed_at,
                expires_at: observed_at + TTL,
                job,
                proposal: None,
                decision: Some(decision),
            }
            .write(&self.out);
        }
        let file = self.template.as_deref().ok_or(Failure::Input)?;
        let (draft, terms) = Draft::prepare(
            file,
            client.credentials(),
            &self.connection.broker,
            observed_at,
        )?;
        let id = draft.id(&client.credentials().identity);
        if jobs.iter().any(|job| job.job_id == id) {
            return Err(Failure::Input);
        }
        Draft::inbox(dir, &self.connection.identity)?;
        let offer = Proposal {
            template: draft.template.clone(),
            draft_id: draft.draft_id.clone(),
            shards: terms.shard_count(),
            estimated_ncu: terms.estimated_ncu(),
        };
        Summary {
            version: 1,
            stop: None,
            planning: None,
            live: false,
            observed_at,
            expires_at: draft.expires_at,
            job: None,
            proposal: Some(offer),
            decision: None,
        }
        .write(&self.out)?;
        draft.save(dir)?;
        eprintln!("Prepared draft {}. No job submitted.", draft.draft_id);
        Ok(())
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
