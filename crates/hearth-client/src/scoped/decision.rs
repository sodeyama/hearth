use super::*;
use hearth_core::{fits_model, scores_agree};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finding {
    Pending,
    TieBreak,
    Verified,
    Refuted,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub finding: Finding,
    pub agreeing: Vec<usize>,
    pub outvoted: Vec<usize>,
}

impl Verdict {
    fn waiting(finding: Finding) -> Self {
        Self {
            finding,
            agreeing: vec![],
            outvoted: vec![],
        }
    }
}

impl Received<'_> {
    pub fn judge(&self, votes: &[Opinion], eligible: &[Account]) -> Option<Verdict> {
        if votes.len() > 3 {
            return None;
        }
        let mut decision = Verdict::waiting(Finding::Pending);
        for (i, v) in votes.iter().enumerate() {
            let q = &v.question.body;
            if !matches!(decision.finding, Finding::Pending | Finding::TieBreak)
                || !eligible.contains(&q.auditor)
                || !self.checked_vote(v, &q.auditor)
                || votes[..i].iter().any(|p| {
                    vote::same(&q.auditor, &p.question.body.auditor)
                        || p.task.slot == v.task.slot
                        || (i == 2 && p.vote.body.issued > q.issued)
                })
            {
                return None;
            }
            if i == 0 {
                continue;
            }
            let (agreeing, outvoted): (Vec<_>, Vec<_>) =
                (0..=i).partition(|&n| scores_agree(&votes[n].scores, &v.scores));
            if agreeing.len() < 2 {
                decision = Verdict::waiting(if i == 1 {
                    Finding::TieBreak
                } else {
                    Finding::Unresolved
                });
            } else {
                let fits = agreeing.iter().any(|&n| fits_model(&votes[n].scores));
                decision = Verdict {
                    finding: if fits {
                        Finding::Verified
                    } else {
                        Finding::Refuted
                    },
                    agreeing,
                    outvoted,
                };
            }
        }
        Some(decision)
    }
}
