//! Agreement between independent executions of a shard (RFC-0002 §5) and between
//! those who score its text (RFC-0006 §3).

use crate::likelihood::{fits_model, scores_agree};
use crate::models::{AuditMethod, JobManifest, ShardReceipt, ShardStatus};

/// A result of a shard, and what the Guild knows about whoever handed it in.
#[derive(Debug, Clone, Copy)]
pub struct Submission<'a> {
    pub receipt: &'a ShardReceipt,
    /// Whether the worker has no open case (RFC-0002 §5.3).
    pub trusted: bool,
}

/// Whether others can still look at a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditWindow {
    /// The dice say that nobody has to.
    Skipped,
    Open,
    /// Nobody came in time.
    Over,
}

/// Outcome of adjudicating the results of a shard so far.
///
/// `agreeing` and `outvoted` index into what was passed to
/// [`ShardVerifier::adjudicate`]. Whoever is in neither list is not paid, and nobody
/// blames them.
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
    /// Nobody has looked at the output although there was a reason to. Nobody is paid,
    /// and the shard starts over.
    StartOver,
    /// The results do not say who is right, so nobody can be paid or blamed.
    Unresolved,
}

/// Checks receipts against the runtimes and audits that a job declares.
#[derive(Debug, Clone)]
pub struct ShardVerifier {
    runtimes: Vec<String>,
    audit: AuditMethod,
}

impl ShardVerifier {
    #[must_use]
    pub fn new(runtimes: Vec<String>, audit: AuditMethod) -> Self {
        Self { runtimes, audit }
    }

    /// Verifier for the runtimes and audits declared in a manifest.
    #[must_use]
    pub fn for_manifest(manifest: &JobManifest) -> Self {
        Self::new(
            manifest.workload.runtimes.clone(),
            manifest.scheduling.audit,
        )
    }

    /// `true` if only the primary's own runtime can audit it.
    #[must_use]
    pub fn requires_same_runtime(&self) -> bool {
        self.audit == AuditMethod::Rerun
    }

    /// Whether a receipt can be judged at all: it used a declared runtime.
    #[must_use]
    pub fn is_admissible(&self, receipt: &ShardReceipt) -> bool {
        self.runtimes.contains(&receipt.runtime)
    }

    /// Whether a receipt can audit another one. No scores say nothing at all.
    #[must_use]
    pub fn is_admissible_audit(&self, audit: &ShardReceipt) -> bool {
        self.is_admissible(audit) && (self.audit == AuditMethod::Rerun || !audit.scores.is_empty())
    }

    /// Whether two executions, or two scorings, support each other.
    #[must_use]
    pub fn agree(&self, a: &ShardReceipt, b: &ShardReceipt) -> bool {
        a.output_sha256 == b.output_sha256
            && match self.audit {
                AuditMethod::Rerun => a.runtime == b.runtime,
                AuditMethod::Likelihood => scores_agree(&a.scores, &b.scores),
            }
    }

    /// Judge a primary receipt against an optional audit.
    #[must_use]
    pub fn verify(&self, primary: &ShardReceipt, audit: Option<&ShardReceipt>) -> ShardStatus {
        if !self.is_admissible(primary) {
            ShardStatus::Rejected
        } else if audit.is_none_or(|audit| match self.audit {
            AuditMethod::Rerun => self.agree(primary, audit),
            AuditMethod::Likelihood => {
                audit.output_sha256 == primary.output_sha256 && fits_model(&audit.scores)
            }
        }) {
            ShardStatus::Verified
        } else {
            ShardStatus::Disputed
        }
    }

    /// Decide a shard from its admissible results, in order of execution: primary, audit,
    /// tie-break. An audit by likelihood consists of two scores.
    ///
    /// # Panics
    ///
    /// Panics if there is no result, or one after the tie-break.
    #[must_use]
    pub fn adjudicate(&self, results: &[Submission<'_>], window: AuditWindow) -> Verdict {
        match results {
            [_] if window == AuditWindow::Open => Verdict::NeedsAudit,
            [primary] if primary.trusted => Verdict::Verified {
                agreeing: vec![0],
                outvoted: vec![],
                audited: false,
            },
            // There was a reason to look at this result.
            [_] => Verdict::StartOver,
            _ if self.audit == AuditMethod::Likelihood => self.adjudicate_scores(results, window),
            _ => self.adjudicate_reruns(results, window),
        }
    }

    fn adjudicate_reruns(&self, results: &[Submission<'_>], window: AuditWindow) -> Verdict {
        let agree = |a: usize, b: usize| self.agree(results[a].receipt, results[b].receipt);
        let (agreeing, outvoted) = match results {
            [_, _] if agree(0, 1) => (vec![0, 1], vec![]),
            [_, _] if window == AuditWindow::Over => return Verdict::Unresolved,
            [_, _] => return Verdict::NeedsTieBreak,
            [_, _, _] if agree(0, 2) => (vec![0, 2], vec![1]),
            [_, _, _] if agree(1, 2) => (vec![1, 2], vec![0]),
            [_, _, _] => return Verdict::Unresolved,
            _ => panic!("a shard is decided by one to three results"),
        };
        Verdict::Verified {
            agreeing,
            outvoted,
            audited: true,
        }
    }

    /// The first result is the output, the others are scores of it.
    fn adjudicate_scores(&self, results: &[Submission<'_>], window: AuditWindow) -> Verdict {
        let fits = |&index: &usize| fits_model(&results[index].receipt.scores);
        let agree = |a: usize, b: usize| self.agree(results[a].receipt, results[b].receipt);
        match results {
            [_, _] if window == AuditWindow::Open => Verdict::NeedsAudit,
            // Somebody who has to be checked themselves cannot check others alone.
            [_, score] if !score.trusted => self.adjudicate(&results[..1], window),
            // One score is nobody's proof, but no reason for doubt either.
            [_, _] if fits(&1) => Verdict::Verified {
                agreeing: vec![0, 1],
                outvoted: vec![],
                audited: false,
            },
            [_, _] => Verdict::Unresolved,
            [_, _, _] if !agree(1, 2) && window != AuditWindow::Over => Verdict::NeedsTieBreak,
            [_, scores @ ..] if (2..=3).contains(&scores.len()) => {
                let last = scores.len();
                let (mut agreeing, mut outvoted): (Vec<_>, Vec<_>) =
                    (1..last).partition(|&index| agree(index, last));
                if agreeing.is_empty() {
                    return Verdict::Unresolved;
                }
                agreeing.push(last);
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
            _ => panic!("scores are decided by one result and up to three scores"),
        }
    }
}
