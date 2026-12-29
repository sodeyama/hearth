//! Core domain models for the Hearth protocol (RFC-0001 v1alpha1).

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::generation::GenerationParams;
use crate::likelihood::Score;
use crate::sample::most_to_score;
use crate::signing::{SecretKey, SignatureError, SigningPayload, verify_signature};

/// Restricted set of loosely-coupled, asynchronous workload primitives.
///
/// Tightly-coupled synchronous pretraining is intentionally excluded so that
/// heterogeneous consumer and lab GPUs can collaborate efficiently over WANs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkloadPrimitive {
    #[serde(rename = "rl.rollout")]
    RlRollout,
    #[serde(rename = "data.synth")]
    DataSynth,
    #[serde(rename = "eval.shard")]
    EvalShard,
    #[serde(rename = "train.local_step")]
    TrainLocalStep,
}

impl WorkloadPrimitive {
    /// Canonical wire string representation of the primitive.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RlRollout => "rl.rollout",
            Self::DataSynth => "data.synth",
            Self::EvalShard => "eval.shard",
            Self::TrainLocalStep => "train.local_step",
        }
    }

    /// Return all supported primitives.
    #[must_use]
    pub const fn all() -> [Self; 4] {
        [
            Self::RlRollout,
            Self::DataSynth,
            Self::EvalShard,
            Self::TrainLocalStep,
        ]
    }
}

impl fmt::Display for WorkloadPrimitive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lifecycle state of an asynchronous compute shard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShardStatus {
    Pending,
    Leased,
    Verified,
    /// An audit contradicts the primary result.
    Disputed,
    Rejected,
}

impl fmt::Display for ShardStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Pending => "pending",
            Self::Leased => "leased",
            Self::Verified => "verified",
            Self::Disputed => "disputed",
            Self::Rejected => "rejected",
        };
        f.write_str(label)
    }
}

/// Accountable, non-anonymous participant anchored to an external handle.
///
/// Examples:
/// - `github:sodeyama`
/// - `orcid:0000-0002-1825-0097`
/// - `domain:ai-lab.example.edu/alice`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Identity {
    pub handle: String,
    pub guild_domain: String,
    pub public_key: String,
}

impl Identity {
    /// Construct a new Guild-bound identity.
    #[must_use]
    pub fn new(
        handle: impl Into<String>,
        guild_domain: impl Into<String>,
        public_key: impl Into<String>,
    ) -> Self {
        Self {
            handle: handle.into(),
            guild_domain: guild_domain.into(),
            public_key: public_key.into(),
        }
    }

    /// Globally unique canonical ID scoped to the vouching Guild.
    #[must_use]
    pub fn canonical_id(&self) -> String {
        format!("{}@{}", self.handle, self.guild_domain)
    }

    /// Whether this looks like the same person, whichever Guild vouches for them. GitHub
    /// does not tell upper from lower case.
    #[must_use]
    pub fn is_like(&self, other: &Self) -> bool {
        self.handle.eq_ignore_ascii_case(&other.handle) || self.public_key == other.public_key
    }
}

/// Descriptive metadata and open-license declaration for a Hearth job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataSpec {
    pub name: String,
    pub author: String,
    pub guild: String,
    pub license: String,
}

/// Publication contract enforced by the Open Artifacts Mandate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSpec {
    pub publish_target: String,
    pub publication_deadline_hours: u32,
}

/// Pinned, declarative execution parameters (zero arbitrary user scripts).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkloadSpec {
    pub primitive: WorkloadPrimitive,
    /// Digest-pinned runtimes the requester considers equivalent.
    pub runtimes: Vec<String>,
    pub model_uri: String,
    pub model_revision: String,
    pub dataset_uri: String,
    pub dataset_sha256: String,
    /// Number of items in the pinned dataset; determines the shard count.
    pub dataset_items: u32,
    /// Labels each completion as passed or failed (RFC-0004).
    #[serde(default)]
    pub verifier: Option<VerifierSpec>,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
}

/// Verifiers built into Hearth. What a name stands for never changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerifierName {
    /// The final answer is a number that equals the expected one.
    #[serde(rename = "hearth.verifiers.numeric_answer_v1")]
    NumericAnswerV1,
}

/// How to tell whether a completion is correct.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifierSpec {
    pub name: VerifierName,
    /// Field of a dataset item that holds the expected answer.
    pub answer_field: String,
}

/// Hardware constraints and probabilistic spot-check parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedulingSpec {
    pub shard_size: u32,
    pub min_vram_gb: u32,
    /// Fixed price of one execution of one shard.
    pub ncu_per_shard: f64,
    pub spot_check_rate: f64,
    #[serde(default)]
    pub audit: AuditMethod,
    /// Let other Guilds see this job, and work on it (RFC-0008 §4.1).
    #[serde(default)]
    pub peers: bool,
}

/// How others check the output of a shard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuditMethod {
    /// Repeat the work with the same runtime and compare the bytes.
    #[default]
    Rerun,
    /// Compute how likely the model is to write the text, with any of the
    /// declared runtimes (RFC-0006).
    Likelihood,
}

/// What scoring a completion costs, compared with writing it (RFC-0007 §5).
const COST_OF_SCORING: f64 = 3.0;

/// An audit by likelihood takes two scores that agree.
const SCORES_PER_AUDIT: f64 = 2.0;

mod estimate;
pub use estimate::LikelihoodEstimate;

/// Complete declarative manifest for a Hearth `AsyncJob`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobManifest {
    pub api_version: String,
    pub kind: String,
    pub metadata: MetadataSpec,
    pub artifact: ArtifactSpec,
    pub workload: WorkloadSpec,
    pub scheduling: SchedulingSpec,
}

/// Fraction of a positive NCU amount left after decaying from `since` to `now`.
pub(crate) fn decay_factor(since: DateTime<Utc>, now: DateTime<Utc>, half_life_days: f64) -> f64 {
    // Whole seconds would let an account that changes every second never decay.
    let elapsed_ms = (now - since).num_milliseconds().max(0) as f64;
    0.5_f64.powf(elapsed_ms / 86_400_000.0 / half_life_days)
}

#[must_use]
pub fn scoring_price(ncu_per_shard: f64, full_shard: u32, scored: u32) -> f64 {
    let share = COST_OF_SCORING * f64::from(scored) / f64::from(full_shard.max(1));
    ncu_per_shard * share.min(1.0)
}

impl JobManifest {
    /// Number of shards needed to cover the dataset.
    #[must_use]
    pub fn shard_count(&self) -> u32 {
        self.workload
            .dataset_items
            .div_ceil(self.scheduling.shard_size)
    }

    /// Dataset items covered by a shard; empty if `shard_index` is out of range.
    #[must_use]
    pub fn shard_items(&self, shard_index: u32) -> Range<u32> {
        let size = self.scheduling.shard_size;
        let end = self.workload.dataset_items;
        let start = shard_index.saturating_mul(size).min(end);
        start..start.saturating_add(size).min(end)
    }

    /// Completions in a shard. 0 if the work is no text.
    #[must_use]
    pub fn completions(&self, shard_index: u32) -> u32 {
        let rollouts = GenerationParams::from_workload(&self.workload)
            .map_or(0, |params| params.rollouts_per_prompt);
        (self.shard_items(shard_index).len() as u32).saturating_mul(rollouts)
    }

    /// Price of scoring this many completions of a shard, which is never more than that
    /// of writing it. The last shard may be smaller than the others, but a completion in
    /// it costs the same.
    #[must_use]
    pub fn scoring_price(&self, scored: u32) -> f64 {
        scoring_price(self.scheduling.ncu_per_shard, self.completions(0), scored)
    }

    /// Price of an audit of a shard. That of a long text may cost less, and one with a
    /// third score more.
    #[must_use]
    pub fn audit_ncu(&self, shard_index: u32) -> f64 {
        match self.scheduling.audit {
            AuditMethod::Rerun => self.scheduling.ncu_per_shard,
            AuditMethod::Likelihood => {
                let scored = most_to_score(self.completions(shard_index));
                SCORES_PER_AUDIT * self.scoring_price(scored)
            }
        }
    }

    /// Expected cost of the whole job, including spot-checks.
    #[must_use]
    pub fn estimated_ncu(&self) -> f64 {
        let audits = self.scheduling.spot_check_rate * self.audit_ncu(0);
        let shard = self.scheduling.ncu_per_shard + audits;
        f64::from(self.shard_count()) * shard
    }
}

/// A member's credit account.
///
/// `ncu` is the balance as of `updated_at`. Read it through
/// [`LedgerPolicy::balance`](crate::LedgerPolicy::balance), which applies decay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub ncu: f64,
    pub updated_at: DateTime<Utc>,
    /// Set when an escrow is forfeited; blocks new jobs, not contributions.
    pub suspended: bool,
}

impl Account {
    /// Open an empty account.
    #[must_use]
    pub const fn open(now: DateTime<Utc>) -> Self {
        Self {
            ncu: 0.0,
            updated_at: now,
            suspended: false,
        }
    }
}

/// Where an [`OpennessEscrow`] stands. Every state but `Locked` is final.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EscrowStatus {
    Locked,
    /// The artifact was published in time and collateral was returned.
    Settled,
    /// The deadline passed without publication and collateral was burned.
    Forfeited,
    /// The job produced nothing to publish and collateral was returned.
    Released,
}

/// Collateral lock guaranteeing that compute drawn from the commons returns
/// a publicly verifiable open-license artifact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpennessEscrow {
    pub job_id: String,
    pub requester_id: String,
    pub locked_ncu: f64,
    /// Share of `locked_ncu` drawn from a positive balance. It keeps decaying
    /// while locked; the remainder was borrowed and is returned in full.
    pub decaying_ncu: f64,
    pub locked_at: DateTime<Utc>,
    pub publish_target_uri: String,
    pub license: String,
    pub publication_window_hours: u32,
    /// Set when the job closes. Slow workers must not cost the requester time.
    pub deadline: Option<DateTime<Utc>>,
    pub status: EscrowStatus,
    pub published_digest: Option<String>,
}

impl OpennessEscrow {
    /// Start the publication clock once the job has closed.
    pub fn start_publication_window(&mut self, closed_at: DateTime<Utc>) {
        let window = Duration::hours(i64::from(self.publication_window_hours));
        self.deadline = Some(closed_at + window);
    }

    /// Collateral returned if the escrow settles at `now`.
    ///
    /// Locking must not shelter credit from decay, so the member ends up with
    /// the balance they would have had without the escrow.
    #[must_use]
    pub fn refundable_ncu(&self, now: DateTime<Utc>, half_life_days: f64) -> f64 {
        let borrowed = self.locked_ncu - self.decaying_ncu;
        borrowed + self.decaying_ncu * decay_factor(self.locked_at, now, half_life_days)
    }
}

/// Signed proof of asynchronous shard execution emitted by a Worker node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShardReceipt {
    pub lease_id: String,
    pub job_id: String,
    pub shard_index: u32,
    pub worker: Identity,
    /// Digest-pinned runtime that produced the output.
    pub runtime: String,
    pub output_sha256: String,
    #[serde(default)]
    pub metrics: BTreeMap<String, f64>,
    /// One score per completion if the worker scored the output instead of
    /// writing it (RFC-0006).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scores: Vec<Score>,
    /// Ed25519 signature by `worker` over every other field.
    #[serde(default)]
    pub signature: String,
}

impl ShardReceipt {
    /// Return the receipt signed with `key`.
    #[must_use]
    pub fn signed(mut self, key: &SecretKey) -> Self {
        self.signature = key.sign(&self.payload());
        self
    }

    /// Check the signature against the worker's stated public key. The caller
    /// must separately check that the key belongs to the worker.
    pub fn verify_signature(&self) -> Result<(), SignatureError> {
        verify_signature(&self.worker.public_key, &self.payload(), &self.signature)
    }

    pub(crate) fn payload(&self) -> SigningPayload {
        let payload = SigningPayload::new("hearth/receipt/v3")
            .field(&self.lease_id)
            .field(&self.job_id)
            .field(self.shard_index.to_be_bytes())
            .field(&self.worker.handle)
            .field(&self.worker.guild_domain)
            .field(&self.worker.public_key)
            .field(&self.runtime)
            .field(&self.output_sha256);
        let bits = |value: &f64| value.to_bits().to_be_bytes();
        let scores = self
            .scores
            .iter()
            .flat_map(|&score| <[f64; 2]>::from(score));
        let scores: Vec<u8> = scores.flat_map(|number| bits(&number)).collect();
        self.metrics
            .iter()
            .fold(payload, |payload, (name, value)| {
                payload.field(name).field(bits(value))
            })
            .field(scores)
    }
}
