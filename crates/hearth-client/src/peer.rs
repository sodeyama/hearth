//! Signed HTTP calls from one broker to another.

use std::time::Duration;

use hearth_core::{SecretKey, verify_signature};
use reqwest::Method;
use serde::de::DeserializeOwned;

use crate::api::{JobStatus, SignedManifest};
use crate::auth::{SIGNATURE_HEADER, answer_payload};
use crate::connection::{ClientError, Connection, Result, read, reason};

/// Largest answer of another broker. A manifest has 2 MiB at most, and a list of
/// jobs is shorter than that even if all of them have the longest names.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
/// How long such an answer may take.
const MAX_ANSWER_TIME: Duration = Duration::from_secs(120);

/// A broker's connection to that of another Guild (RFC-0008 §4.4).
///
/// Members choose their broker, but a peer is a stranger. No answer can fill the
/// memory of the caller or take forever. Each has to be signed with the key that the
/// operators exchanged, so nobody on the way can invent one. The peer has decided
/// something only if the error is [`ClientError::Refused`] and not transient.
#[derive(Debug, Clone)]
pub struct PeerClient {
    connection: Connection,
    /// Public key of the other broker.
    peer_key: String,
}

impl PeerClient {
    /// Connect as the Guild `own_domain` to the broker of the Guild `peer`, whose
    /// answers are signed with `peer_key`.
    pub fn new(
        base_url: &str,
        peer: &str,
        peer_key: &str,
        own_domain: &str,
        key: SecretKey,
    ) -> Result<Self> {
        let connection = Connection::new(base_url, peer, own_domain.to_string(), key)?;
        Ok(Self {
            connection: connection.max_time(MAX_ANSWER_TIME),
            peer_key: peer_key.to_string(),
        })
    }

    /// Wait for another time than two minutes.
    #[must_use]
    pub fn max_time(mut self, limit: Duration) -> Self {
        self.connection = self.connection.max_time(limit);
        self
    }

    /// Jobs of the other Guild that are open to this one.
    pub async fn jobs(&self) -> Result<Vec<JobStatus>> {
        self.get("/v1/jobs").await
    }

    pub async fn manifest(&self, job_id: &str) -> Result<SignedManifest> {
        self.get(&format!("/v1/jobs/{job_id}/manifest")).await
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let (question, response) = self.connection.ask(Method::GET, path, vec![]).await?;
        let status = response.status();
        let unproven = |message: String| ClientError::Unproven { status, message };
        let signature = response.headers().get(SIGNATURE_HEADER).cloned();
        let signature = signature.as_ref().and_then(|text| text.to_str().ok());
        let body = match read(response, MAX_ANSWER_BYTES).await {
            Err(ClientError::TooLarge(_)) => {
                return Err(unproven("the answer is too long to check".to_string()));
            }
            body => body?,
        };
        let payload = answer_payload(&question, status.as_u16(), &body);
        let proof = verify_signature(&self.peer_key, &payload, signature.unwrap_or_default());
        if status.is_success() {
            proof.map_err(|err| unproven(err.to_string()))?;
            return Ok(serde_json::from_slice(&body)?);
        }
        let message = reason(&body);
        Err(match proof {
            Ok(()) => ClientError::Refused { status, message },
            Err(_) => unproven(message),
        })
    }
}
