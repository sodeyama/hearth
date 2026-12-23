//! Agreement between independent executions of a shard (RFC-0002 §5) and between
//! those who score its text (RFC-0006 §3).

use crate::likelihood::{fits_model, scores_agree};
use crate::models::{JobManifest, ShardReceipt, ShardStatus, ToleranceSpec};

/// How two results are compared.
#[derive(Debug, Clone, PartialEq)]
pub enum Comparison {
    /// Same runtime and bit-identical output.
    Exact,
    /// The named metric differs by at most `epsilon`, whatever the runtime.
    Tolerance { metric: String, epsilon: f64 },
    /// Others score the output of the first worker instead of repeating it.
    Likelihood,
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
        /// Whether enough others checked the output to catch a false one.
        audited: bool,
    },
    /// The model cannot have written the output, so the shard starts over.
    Refuted {
        agreeing: Vec<usize>,
        outvoted: Vec<usize>,
    },
    /// The results do not say who is right, so nobody can be paid or blamed.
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
                Comparison::Exact | Comparison::Likelihood => true,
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
            Comparison::Likelihood => {
                a.output_sha256 == b.output_sha256 && scores_agree(&a.scores, &b.scores)
            }
        }
    }

    /// Judge a primary receipt against an optional audit.
    #[must_use]
    pub fn verify(&self, primary: &ShardReceipt, audit: Option<&ShardReceipt>) -> ShardStatus {
        if !self.is_admissible(primary) {
            ShardStatus::Rejected
        } else if audit.is_none_or(|audit| match self.comparison {
            Comparison::Likelihood => {
                audit.output_sha256 == primary.output_sha256 && fits_model(&audit.scores)
            }
            _ => self.agree(primary, audit),
        }) {
            ShardStatus::Verified
        } else {
            ShardStatus::Disputed
        }
    }

    /// Decide a shard from its admissible receipts, in order of execution:
    /// primary, audit, tie-break. An audit by likelihood consists of two
    /// receipts. `audited` says whether to wait for an audit that is missing.
    ///
    /// # Panics
    ///
    /// Panics if there is no receipt, or one after the tie-break.
    #[must_use]
    pub fn adjudicate(&self, receipts: &[ShardReceipt], audited: bool) -> Verdict {
        if self.comparison == Comparison::Likelihood {
            return self.adjudicate_scores(receipts, audited);
        }
        match receipts {
            [_] if audited => Verdict::NeedsAudit,
            [_] => Verdict::Verified {
                agreeing: vec![0],
                outvoted: vec![],
                audited: false,
            },
            [primary, audit] if self.agree(primary, audit) => Verdict::Verified {
                agreeing: vec![0, 1],
                outvoted: vec![],
                audited: true,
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
                Verdict::Verified {
                    agreeing,
                    outvoted,
                    audited: true,
                }
            }
            _ => panic!("a shard is decided by one to three receipts"),
        }
    }

    /// The first receipt is for the output, the others are for scoring it.
    fn adjudicate_scores(&self, receipts: &[ShardReceipt], audited: bool) -> Verdict {
        let fits = |&index: &usize| fits_model(&receipts[index].scores);
        match receipts {
            [_] | [_, _] if audited => Verdict::NeedsAudit,
            [_] => Verdict::Verified {
                agreeing: vec![0],
                outvoted: vec![],
                audited: false,
            },
            // One score is nobody's proof, but no reason for doubt either.
            [_, _] if fits(&1) => Verdict::Verified {
                agreeing: vec![0, 1],
                outvoted: vec![],
                audited: false,
            },
            [_, _] => Verdict::Unresolved,
            [_, a, b] if !self.agree(a, b) => Verdict::NeedsTieBreak,
            [_, scorers @ ..] if (2..=3).contains(&scorers.len()) => {
                let (last, earlier) = scorers.split_last().expect("there are two or three");
                let (mut agreeing, mut outvoted): (Vec<_>, Vec<_>) =
                    (1..=earlier.len()).partition(|&index| self.agree(&receipts[index], last));
                if agreeing.is_empty() {
                    return Verdict::Unresolved;
                }
                agreeing.push(scorers.len());
                // Scores that agree may still lie on both sides of the limit.
                if agreeing.iter().any(fits) {
                    agreeing.insert(0, 0);
                    Verdict::Verified {
                        agreeing,
                        outvoted,
                        audited: true,
                    }
                } else {
                    outvoted.insert(0, 0);
                    Verdict::Refuted { agreeing, outvoted }
                }
            }
            _ => panic!("scores are decided by one receipt and up to three scores"),
        }
    }
}
