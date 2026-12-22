//! Pluggable shard verification strategies for asynchronous compute.
//!
//! Hearth pairs deterministic verifiers (for workloads with cheap ground-truth
//! checkers like unit tests or math solvers) with probabilistic peer spot-checks
//! (for stochastic or cross-architecture floating-point workloads).

use crate::models::{ShardReceipt, ShardStatus};

/// Interface for verifying a primary shard receipt against an optional peer audit.
pub trait ShardVerifier {
    /// Return [`ShardStatus::Verified`] when integrity checks pass, or
    /// [`ShardStatus::Disputed`]/[`ShardStatus::Rejected`] on mismatch.
    fn verify(&self, primary: &ShardReceipt, audit: Option<&ShardReceipt>) -> ShardStatus;
}

/// Deterministic verifier requiring matching pinned runtime digests and
/// bitwise-identical output SHA-256 hashes.
#[derive(Debug, Clone)]
pub struct ExactDigestVerifier {
    expected_runtime_digest: String,
}

impl ExactDigestVerifier {
    #[must_use]
    pub fn new(expected_runtime_digest: impl Into<String>) -> Self {
        Self {
            expected_runtime_digest: expected_runtime_digest.into(),
        }
    }
}

impl ShardVerifier for ExactDigestVerifier {
    fn verify(&self, primary: &ShardReceipt, audit: Option<&ShardReceipt>) -> ShardStatus {
        if primary.runtime_digest != self.expected_runtime_digest {
            return ShardStatus::Rejected;
        }
        let Some(audit) = audit else {
            return ShardStatus::Verified;
        };
        if audit.runtime_digest != self.expected_runtime_digest {
            return ShardStatus::Disputed;
        }
        if primary.output_sha256 == audit.output_sha256 {
            ShardStatus::Verified
        } else {
            ShardStatus::Disputed
        }
    }
}

/// Cross-hardware verifier for heterogeneous fleets (e.g., CUDA vs. Apple Silicon MLX)
/// where minor FP16/BF16 rounding differences prevent bitwise-identical hashes.
///
/// Compares a named scalar metric within an explicit tolerance `epsilon`.
#[derive(Debug, Clone)]
pub struct MetricToleranceVerifier {
    expected_runtime_digest: String,
    metric_key: String,
    tolerance: f64,
}

impl MetricToleranceVerifier {
    #[must_use]
    pub fn new(
        expected_runtime_digest: impl Into<String>,
        metric_key: impl Into<String>,
        tolerance: f64,
    ) -> Self {
        Self {
            expected_runtime_digest: expected_runtime_digest.into(),
            metric_key: metric_key.into(),
            tolerance,
        }
    }
}

impl ShardVerifier for MetricToleranceVerifier {
    fn verify(&self, primary: &ShardReceipt, audit: Option<&ShardReceipt>) -> ShardStatus {
        if primary.runtime_digest != self.expected_runtime_digest {
            return ShardStatus::Rejected;
        }
        let Some(&primary_val) = primary.metrics.get(&self.metric_key) else {
            return ShardStatus::Rejected;
        };
        let Some(audit) = audit else {
            return ShardStatus::Verified;
        };
        let Some(&audit_val) = audit.metrics.get(&self.metric_key) else {
            return ShardStatus::Disputed;
        };

        if (primary_val - audit_val).abs() <= self.tolerance {
            ShardStatus::Verified
        } else {
            ShardStatus::Disputed
        }
    }
}
