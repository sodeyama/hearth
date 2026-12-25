//! Signed HTTP calls from one broker to another.

use std::time::Duration;

use hearth_core::SecretKey;
use serde::de::DeserializeOwned;

use crate::api::{JobStatus, SignedManifest};
use crate::connection::{Connection, Result, read};

/// Largest answer of another broker. A manifest has 2 MiB at most, and a list
/// needs less than 1 KiB for each job unless somebody chose a very long name.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
/// How long such an answer may take.
const MAX_ANSWER_TIME: Duration = Duration::from_secs(120);

/// A broker's connection to that of another Guild (RFC-0008 §4.4).
///
/// Members choose their broker, but a peer is a stranger. It can neither fill
/// the memory of the caller nor keep them waiting forever.
#[derive(Debug, Clone)]
pub struct PeerClient {
    connection: Connection,
}

impl PeerClient {
    /// Connect as the Guild `own_domain` to the broker of the Guild `peer`.
    pub fn new(base_url: &str, peer: &str, own_domain: &str, key: SecretKey) -> Result<Self> {
        let connection = Connection::new(base_url, peer, own_domain.to_string(), key)?;
        Ok(Self { connection }.max_time(MAX_ANSWER_TIME))
    }

    /// Wait for another time than two minutes.
    #[must_use]
    pub fn max_time(self, limit: Duration) -> Self {
        let connection = self.connection.max_time(limit);
        Self { connection }
    }

    /// Jobs of the other Guild that are open to this one.
    pub async fn jobs(&self) -> Result<Vec<JobStatus>> {
        self.get("/v1/jobs").await
    }

    pub async fn manifest(&self, job_id: &str) -> Result<SignedManifest> {
        self.get(&format!("/v1/jobs/{job_id}/manifest")).await
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let response = self.connection.get(path).await?;
        Ok(serde_json::from_slice(
            &read(response, MAX_ANSWER_BYTES).await?,
        )?)
    }
}
