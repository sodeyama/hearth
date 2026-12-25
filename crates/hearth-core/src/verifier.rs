//! Agreement between independent executions of a shard (RFC-0002 §5) and between
//! those who score its text (RFC-0006 §3), also if they are from other Guilds
//! (RFC-0008 §5.1).

use crate::likelihood::{fits_model, scores_agree};
use crate::models::{AuditMethod, JobManifest, ShardReceipt, ShardStatus};

/// A result of a shard, and what the Guild knows about whoever handed it in.
#[derive(Debug, Clone, Copy)]
pub struct Submission<'a> {
    pub receipt: &'a ShardReceipt,
    /// Whether the worker, or their whole Guild if it is a peer, has no open case
    /// (RFC-0002 §5.3, RFC-0008 §5.2).
    pub trusted: bool,
    /// Whether they were working for another Guild when they got the lease.
    pub from_peer: bool,
    /// Whether it no longer helps to decide, see [`Verdict::SetAside`].
    pub set_aside: bool,
}

/// Who may give the next score of a text, besides members of the requesting Guild who did
/// not write it. Nobody scores a text twice, and its requester never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scorers {
    /// Whoever wrote the text.
    pub writer: bool,
    /// Members of other Guilds.
    pub peers: bool,
}

impl Scorers {
    /// Who may go on after these results, of which the first one is the text.
    ///
    /// The writer never comes first, because they would gain from letting the window pass.
    /// A third score always blames somebody, so it is not from the writer or a peer. Once
    /// a peer has written or scored the text, neither of them goes on.
    #[must_use]
    pub fn after(results: &[Submission<'_>]) -> Self {
        let is_shared = involves_peers(results);
        Self {
            writer: !is_shared && results.len() == 2,
            peers: !is_shared && results.len() <= 2,
        }
    }
}

/// How many members have to be able to score a text before a peer writes it or scores it
/// (RFC-0008 §4.1). Two of them decide, and a third one if they differ. With only two, one
/// who lies could keep every audit from coming to a verdict.
///
/// Neither the requester nor the writer counts, nor whoever has an open case.
pub const MEMBERS_PER_AUDIT: usize = 3;

/// Whether a peer wrote the text, or has scored it.
fn involves_peers(results: &[Submission<'_>]) -> bool {
    results.iter().any(|result| result.from_peer)
}

/// Whether others still look at these results after their job was cancelled. Whoever
/// cancels a job does not care for more opinions, but others may depend on them: a peer
/// who wants to be paid, and whoever has to know if somebody with an open case, or a peer,
/// goes on inventing texts.
#[must_use]
pub fn outlasts_job(results: &[Submission<'_>]) -> bool {
    involves_peers(results) || results.first().is_some_and(|text| !text.trusted)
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
    /// There was a reason to look at the output, but nobody has, or it is from a peer and
    /// members do not agree that it fits. Nobody is paid, and the shard starts over.
    StartOver {
        /// Whether somebody has contradicted the output or another score.
        contradicted: bool,
    },
    /// The one at this place is the score of a peer. It would blame somebody, or make the
    /// shard fail. So set it aside and go on with an open [`AuditWindow`]. If members
    /// decide in the end, they also decide about this score.
    SetAside(usize),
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

    /// Who may look at a shard next, besides members who have nothing to do with it. Nobody
    /// repeats what they ran themselves.
    #[must_use]
    pub fn next_scorers(&self, results: &[Submission<'_>]) -> Scorers {
        match self.audit {
            AuditMethod::Likelihood => Scorers::after(results),
            AuditMethod::Rerun => Scorers {
                writer: false,
                peers: false,
            },
        }
    }

    /// Decide a shard from its admissible results, in order of execution: primary, audit,
    /// tie-break. An audit by likelihood consists of two scores.
    ///
    /// # Panics
    ///
    /// Panics if there is no result, or one after the tie-break that is not set aside.
    #[must_use]
    pub fn adjudicate(&self, results: &[Submission<'_>], window: AuditWindow) -> Verdict {
        match results {
            [_] if window == AuditWindow::Open => Verdict::NeedsAudit,
            // The Guild does not vouch for a peer. If the dice wanted somebody to look at
            // its text, somebody has to.
            [primary]
                if primary.trusted && (window == AuditWindow::Skipped || !primary.from_peer) =>
            {
                Verdict::Verified {
                    agreeing: vec![0],
                    outvoted: vec![],
                    audited: false,
                }
            }
            // There was a reason to look at this result.
            [_] => Verdict::StartOver {
                contradicted: false,
            },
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
        let text = &results[0];
        let fits = |&index: &usize| fits_model(&results[index].receipt.scores);
        let agree = |a: usize, b: usize| self.agree(results[a].receipt, results[b].receipt);
        // Given by a member of the requesting Guild who did not write the text.
        let independent = |&index: &usize| {
            let score = &results[index];
            !score.from_peer && score.receipt.worker.handle != text.receipt.worker.handle
        };
        let undecided = if text.from_peer {
            Verdict::StartOver { contradicted: true }
        } else {
            Verdict::Unresolved
        };
        let (set_aside, scores): (Vec<_>, Vec<_>) =
            (1..results.len()).partition(|&index| results[index].set_aside);

        match scores[..] {
            [] | [_] if window == AuditWindow::Open => return Verdict::NeedsAudit,
            // One score is nobody's proof, but no reason for doubt either. That of somebody
            // who has to be checked themselves is as good as none.
            [score] if results[score].trusted && independent(&score) => {
                return if fits(&score) {
                    Verdict::Verified {
                        agreeing: vec![0, score],
                        outvoted: vec![],
                        audited: false,
                    }
                } else {
                    undecided
                };
            }
            [] | [_] => return self.adjudicate(&results[..1], AuditWindow::Over),
            [a, b] if !agree(a, b) && window != AuditWindow::Over => return Verdict::NeedsTieBreak,
            [_, _] | [_, _, _] => {}
            _ => panic!("a text has at most three scores that count"),
        }

        let last = scores[scores.len() - 1];
        let (mut agreeing, mut outvoted): (Vec<_>, Vec<_>) =
            scores.iter().partition(|&index| agree(*index, last));
        // Scores that agree may still lie on both sides of the limit.
        let fits = agreeing.iter().any(fits);
        let is_decided = match agreeing.iter().filter(|index| independent(index)).count() {
            0 => false,
            // The other one is from the writer or from a peer. The writer is enough among
            // members (RFC-0006 §3). A peer can only help to accept what a member wrote.
            1 if involves_peers(results) => {
                fits && outvoted.is_empty() && set_aside.is_empty() && !text.from_peer
            }
            1 => agreeing.len() > 1,
            _ => true,
        };
        if !is_decided {
            let peer = scores.iter().find(|&&index| results[index].from_peer);
            return peer.map_or(undecided, |&index| Verdict::SetAside(index));
        }
        let (right, wrong): (Vec<_>, Vec<_>) = set_aside
            .into_iter()
            .partition(|&index| agreeing.iter().any(|&other| agree(index, other)));
        agreeing.extend(right);
        outvoted.extend(wrong);
        if fits {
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
}
