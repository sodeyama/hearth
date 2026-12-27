//! JSON bodies of the broker API (RFC-0002).

use chrono::{DateTime, Utc};
use hearth_core::{EscrowStatus, Identity, WorkloadPrimitive, WorkloadSpec};
use serde::{Deserialize, Serialize};

/// `POST /v1/jobs`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitJob {
    /// The manifest exactly as written, since the signature covers its bytes.
    pub manifest: String,
    /// See [`crate::auth::manifest_payload`].
    pub signature: String,
}

/// `GET /v1/jobs/{job_id}/manifest`: what another Guild needs to check a job
/// without believing the broker (RFC-0008 §4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedManifest {
    pub manifest: String,
    /// Made by the requester, see [`crate::auth::manifest_payload`].
    pub signature: String,
    pub requester: Identity,
}

/// Progress of a job and its escrow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobStatus {
    pub job_id: String,
    pub name: String,
    pub requester_id: String,
    pub submitted_at: DateTime<Utc>,
    pub cancelled: bool,
    pub closed_at: Option<DateTime<Utc>>,
    pub shards: ShardCounts,
    /// How often workers began a shard and did not finish it.
    #[serde(default)]
    pub given_up: u32,
    /// Digest of the concatenated verified outputs, once the job has closed.
    pub artifact_sha256: Option<String>,
    pub escrow: EscrowView,
}

/// The extra fields of a single job shown to a peer (RFC-0008 §7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerJobStatus {
    #[serde(flatten)]
    pub job: JobStatus,
    /// Absent on an open job or an old broker. Empty if nothing was verified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_outputs: Option<Vec<VerifiedOutput>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reported_at: Option<DateTime<Utc>>,
}

/// One part of the published file, in shard order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedOutput {
    pub shard_index: u32,
    pub sha256: String,
    pub size: u64,
}

/// Shards by outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardCounts {
    pub total: u32,
    pub open: u32,
    pub verified: u32,
    /// Verified shards whose output others have checked.
    pub audited: u32,
    pub failed: u32,
    /// Verified shards that nobody has audited, from workers of another Guild who were
    /// wrong about something else. These may be wrong as well.
    #[serde(default)]
    pub doubtful: u32,
}

/// Public view of a job's Openness Escrow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EscrowView {
    pub status: EscrowStatus,
    pub locked_ncu: f64,
    pub publish_target: String,
    pub deadline: Option<DateTime<Utc>>,
    /// Publication that the requester reported.
    pub claim: Option<PublicationClaim>,
    /// Why the last check did not confirm it. The broker checks again.
    pub problem: Option<String>,
}

/// `POST /v1/jobs/{job_id}/publication`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicationClaim {
    /// Immutable revision at the publish target, such as a commit hash.
    pub revision: String,
    /// The file within the repository.
    pub path: String,
    pub sha256: String,
}

/// `POST /v1/leases`: what this worker is able and willing to run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseRequest {
    /// Runtimes the operator has approved, in order of preference.
    pub runtimes: Vec<String>,
    pub vram_gb: u32,
    /// Primitives the worker accepts. Empty means all of them.
    #[serde(default)]
    pub primitives: Vec<WorkloadPrimitive>,
}

/// What a peer has checked and is willing to take (RFC-0008 §4.2).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerLeaseRequest {
    pub offer: LeaseRequest,
    pub worker: PeerWorker,
    pub jobs: Vec<String>,
    pub max_quoted_ncu: f64,
    pub rules: u32,
}

/// The Guild comes from the signature on the request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerWorker {
    pub handle: String,
    pub public_key: String,
}

/// Largest output of a shard.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

fn default_max_output_bytes() -> usize {
    MAX_OUTPUT_BYTES
}

/// A shard assigned to a worker.
///
/// Whether it is the first execution or repeats one is deliberately not
/// disclosed. Neither is how many others score the same output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lease {
    pub lease_id: String,
    pub job_id: String,
    pub shard_index: u32,
    /// Dataset items to process: `items_start..items_end`.
    pub items_start: u32,
    pub items_end: u32,
    /// The one runtime to use, chosen from those the worker offered.
    pub runtime: String,
    pub workload: WorkloadSpec,
    /// If set, the task is to score the output with this SHA-256 instead of
    /// producing one (RFC-0006).
    #[serde(default)]
    pub output_to_score: Option<String>,
    /// Places of the completions to score in that output, in ascending order.
    #[serde(default)]
    pub completions_to_score: Vec<u32>,
    /// What the requesting Guild will read, absent in older leases.
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: usize,
    pub quoted_ncu: f64,
    pub expires_at: DateTime<Utc>,
}

/// Response to `POST /v1/leases/{lease_id}/renew`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renewal {
    pub expires_at: DateTime<Utc>,
}

/// Response to `PUT /v1/leases/{lease_id}/output`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredOutput {
    pub sha256: String,
}

/// `GET /v1/members/me`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemberStatus {
    pub member_id: String,
    pub balance_ncu: f64,
    /// Promised to workers for shards that are running or being checked.
    pub reserved_ncu: f64,
    /// Verdicts that this member lost and no operator has looked at yet. With any of
    /// them, results only count if somebody else has checked them.
    pub open_cases: u32,
    pub suspended: bool,
}

/// Body of every error response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}
