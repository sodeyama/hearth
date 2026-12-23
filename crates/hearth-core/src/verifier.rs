//! Agreement between independent executions of a shard (RFC-0002 §5).

use crate::models::{JobManifest, ShardReceipt, ShardStatus, ToleranceSpec};

/// How two results are compared.
#[derive(Debug, Clone, PartialEq)]
pub enum Comparison {
    /// Same runtime and bit-identical output.
    Exact,
    /// The named metric differs by at most `epsilon`, whatever the runtime.
    Tolerance { metric: String, epsilon: f64 },
}

/// Outcome of adjudicating the receipts collected for a shard so far.
///
/// `agreeing` and `outvoted` index into the receipts passed to
/// [`ShardVerifier::adjudicate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    NeedsAudit,
    NeedsTieBreak,
    Verified {
        agreeing: Vec<usize>,
        outvoted: Vec<usize>,
    },
    /// No two of three results agree, so nobody can be paid or blamed.
    Unresolved,
}

/// Checks receipts against the runtimes and tolerance a job declares.
#[derive(Debug, Clone)]
pub struct ShardVerifier {
    runtimes: Vec<String>,
    comparison: Comparison,
}

impl ShardVerifier {
    #[must_use]
    pub fn new(runtimes: Vec<String>, comparison: Comparison) -> Self {
        Self {
            runtimes,
            comparison,
        }
    }

    /// Verifier for the runtimes and tolerance declared in a manifest.
    #[must_use]
    pub fn for_manifest(manifest: &JobManifest) -> Self {
        let comparison = match manifest.scheduling.tolerance.clone() {
            None => Comparison::Exact,
            Some(ToleranceSpec { metric, epsilon }) => Comparison::Tolerance { metric, epsilon },
        };
        Self::new(manifest.workload.runtimes.clone(), comparison)
    }

    /// `true` if only the primary's own runtime can audit it.
    #[must_use]
    pub fn requires_same_runtime(&self) -> bool {
        self.comparison == Comparison::Exact
    }

    /// Whether a receipt can be judged at all: it used a declared runtime and
    /// reports the metric the job compares.
    #[must_use]
    pub fn is_admissible(&self, receipt: &ShardReceipt) -> bool {
        self.runtimes.contains(&receipt.runtime)
            && match &self.comparison {
                Comparison::Exact => true,
                Comparison::Tolerance { metric, .. } => receipt
                    .metrics
                    .get(metric)
                    .is_some_and(|value| value.is_finite()),
            }
    }

    /// Whether two results support each other.
    #[must_use]
    pub fn agree(&self, a: &ShardReceipt, b: &ShardReceipt) -> bool {
        match &self.comparison {
            Comparison::Exact => a.runtime == b.runtime && a.output_sha256 == b.output_sha256,
            Comparison::Tolerance { metric, epsilon } => {
                match (a.metrics.get(metric), b.metrics.get(metric)) {
                    (Some(a), Some(b)) => (a - b).abs() <= *epsilon,
                    _ => false,
                }
            }
        }
    }

    /// Judge a primary receipt against an optional audit.
    #[must_use]
    pub fn verify(&self, primary: &ShardReceipt, audit: Option<&ShardReceipt>) -> ShardStatus {
        if !self.is_admissible(primary) {
            ShardStatus::Rejected
        } else if audit.is_none_or(|audit| self.agree(primary, audit)) {
            ShardStatus::Verified
        } else {
            ShardStatus::Disputed
        }
    }

    /// Decide a shard from its admissible receipts, in order of execution:
    /// primary, audit, tie-break. `audited` says whether the shard was sampled.
    ///
    /// # Panics
    ///
    /// Panics unless one to three receipts are given.
    #[must_use]
    pub fn adjudicate(&self, receipts: &[ShardReceipt], audited: bool) -> Verdict {
        match receipts {
            [_] if audited => Verdict::NeedsAudit,
            [_] => Verdict::Verified {
                agreeing: vec![0],
                outvoted: vec![],
            },
            [primary, audit] if self.agree(primary, audit) => Verdict::Verified {
                agreeing: vec![0, 1],
                outvoted: vec![],
            },
            [_, _] => Verdict::NeedsTieBreak,
            [primary, audit, tie_break] => {
                // Under a tolerance the tie-breaker may agree with both.
                let supported = [
                    self.agree(primary, tie_break),
                    self.agree(audit, tie_break),
                    true,
                ];
                if !supported[0] && !supported[1] {
                    return Verdict::Unresolved;
                }
                let (agreeing, outvoted) = (0..3).partition(|&i| supported[i]);
                Verdict::Verified { agreeing, outvoted }
            }
            _ => panic!("a shard is decided by one to three receipts"),
        }
    }
}
