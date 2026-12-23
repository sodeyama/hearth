//! Where artifacts are published, and what follows from looking there
//! (RFC-0005).

use chrono::{DateTime, Duration, Utc};

use crate::names::{is_commit, is_repository};

/// A public repository or record that a manifest promises to publish to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishTarget {
    /// `<owner>/<name>`, as in the other two repositories.
    HuggingFaceDataset(String),
    HuggingFaceModel(String),
    GitHub(String),
    /// Number of the record.
    Zenodo(String),
}

impl PublishTarget {
    /// Read an `artifact.publish_target`. `None` if it does not name exactly one
    /// repository or record on a known host.
    #[must_use]
    pub fn parse(uri: &str) -> Option<Self> {
        let after = |prefixes: [&str; 2]| prefixes.iter().find_map(|p| uri.strip_prefix(p));
        let repository = |name: &str| is_repository(name).then(|| name.to_string());
        if let Some(name) = after(["hf://", "https://huggingface.co/"]) {
            match name.strip_prefix("datasets/") {
                Some(name) => repository(name).map(Self::HuggingFaceDataset),
                None => repository(name).map(Self::HuggingFaceModel),
            }
        } else if let Some(name) = after(["github://", "https://github.com/"]) {
            repository(name).map(Self::GitHub)
        } else {
            let record = after(["zenodo://", "https://zenodo.org/records/"])?;
            (!record.is_empty() && record.bytes().all(|b| b.is_ascii_digit()))
                .then(|| Self::Zenodo(record.to_string()))
        }
    }

    /// Whether `revision` can name one immutable state of the target.
    #[must_use]
    pub fn accepts_revision(&self, revision: &str) -> bool {
        match self {
            Self::HuggingFaceDataset(_) | Self::HuggingFaceModel(_) | Self::GitHub(_) => {
                is_commit(revision)
            }
            Self::Zenodo(_) => !revision.trim().is_empty(),
        }
    }
}

/// What a look at the publish target showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// The artifact is public as promised.
    Confirmed,
    /// The host answered, and something is not as promised.
    Refuted(String),
    /// The host did not answer, or not in a way that settles the question.
    Undecided(String),
}

/// What to do about a reported publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportVerdict {
    Settle,
    Forfeit { problem: String },
    CheckAgain { at: DateTime<Utc>, problem: String },
}

/// Hosts may need a moment until something new is visible, and requesters may
/// need one to notice a mistake.
const PATIENCE: Duration = Duration::hours(24);
const SHORTEST_PAUSE: Duration = Duration::minutes(1);
const LONGEST_PAUSE: Duration = Duration::hours(6);

/// Decide what follows from checking a report that was made at `reported_at`.
///
/// Only a host that answers can cost a requester the collateral. Otherwise an
/// outage would.
#[must_use]
pub fn judge_report(
    finding: Finding,
    reported_at: DateTime<Utc>,
    deadline: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> ReportVerdict {
    let age = now - reported_at;
    let is_late = deadline.is_some_and(|deadline| now > deadline);
    let problem = match finding {
        Finding::Confirmed => return ReportVerdict::Settle,
        Finding::Refuted(problem) if is_late && age >= PATIENCE => {
            return ReportVerdict::Forfeit { problem };
        }
        Finding::Refuted(problem) | Finding::Undecided(problem) => problem,
    };
    ReportVerdict::CheckAgain {
        at: now + age.clamp(SHORTEST_PAUSE, LONGEST_PAUSE),
        problem,
    }
}
