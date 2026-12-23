//! Core domain models for the Hearth protocol (RFC-0001 v1alpha1).

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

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
    /// Triggered when peer spot-check diverges beyond tolerance.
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
    #[serde(default)]
    pub verifier: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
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
    /// Accept results that differ within a tolerance instead of requiring
    /// bit-identical output from the same runtime.
    #[serde(default)]
    pub tolerance: Option<ToleranceSpec>,
}

/// Metric comparison used when outputs are not expected to be bit-identical.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToleranceSpec {
    pub metric: String,
    pub epsilon: f64,
}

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
fn decay_factor(since: DateTime<Utc>, now: DateTime<Utc>, half_life_days: f64) -> f64 {
    let elapsed_secs = (now - since).num_seconds().max(0) as f64;
    0.5_f64.powf(elapsed_secs / 86_400.0 / half_life_days)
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

    /// Expected cost of the whole job, including spot-checks.
    #[must_use]
    pub fn estimated_ncu(&self) -> f64 {
        f64::from(self.shard_count())
            * self.scheduling.ncu_per_shard
            * (1.0 + self.scheduling.spot_check_rate)
    }
}

/// Non-transferable Normalized Compute Unit (NCU) ledger balance entry.
///
/// Positive balances decay exponentially over time to prevent early actors
/// from hoarding permanent queue priority. Negative balances (short-term
/// overdraft) never decay and must be repaid through verified compute work.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ComputeCredit {
    pub ncu_balance: f64,
    pub last_updated: DateTime<Utc>,
    pub half_life_days: f64,
}

impl ComputeCredit {
    /// Return the time-decayed effective balance for positive credits, or the
    /// unchanged balance for negative compute debt.
    #[must_use]
    pub fn effective_balance(&self, now: DateTime<Utc>) -> f64 {
        if self.ncu_balance <= 0.0 {
            return self.ncu_balance;
        }
        self.ncu_balance * decay_factor(self.last_updated, now, self.half_life_days)
    }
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
    pub deadline: DateTime<Utc>,
    pub settled: bool,
    pub forfeited: bool,
    pub published_digest: Option<String>,
}

impl OpennessEscrow {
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
pub struct ShardReceipt {
    pub job_id: String,
    pub shard_index: u32,
    pub worker: Identity,
    pub output_sha256: String,
    pub ncu_claimed: f64,
    pub runtime_digest: String,
    pub signature: String,
    #[serde(default)]
    pub metrics: BTreeMap<String, f64>,
}
