//! Where artifacts are published (RFC-0005).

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
