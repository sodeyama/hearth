//! Signed HTTP calls from one broker to another.

use std::time::Duration;

use chrono::{DateTime, Utc};
use hearth_core::{SecretKey, ShardReceipt, SignedAccount, verify_signature};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;

use crate::api::{
    JobStatus, Lease, MAX_OUTPUT_BYTES, PeerJobStatus, PeerLeaseRequest, Renewal, SignedManifest,
    StoredOutput,
};
use crate::auth::{SIGNATURE_HEADER, answer_payload};
use crate::connection::{
    ClientError, Connection, Result, checked_reason, lease_path, read, reason,
};

/// Largest answer other than an output. A manifest has 2 MiB at most, and a list of
/// jobs is shorter than that even if all of them have the longest names.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
/// How long such an answer may take.
const MAX_ANSWER_TIME: Duration = Duration::from_secs(120);

enum Transfer {
    Control,
    Message,
    Upload,
    Download(usize),
}

/// Even a signed answer has to make sense for this call.
struct Answer {
    status: StatusCode,
    body: Vec<u8>,
}

impl Answer {
    fn expect(self, expected: StatusCode) -> Result<Vec<u8>> {
        if self.status != expected {
            return Err(ClientError::InvalidAnswer(format!(
                "expected {expected}, got {}",
                self.status
            )));
        }
        Ok(self.body)
    }

    fn json<T: DeserializeOwned>(self) -> Result<T> {
        let body = self.expect(StatusCode::OK)?;
        serde_json::from_slice(&body).map_err(|err| {
            // The error itself can quote an arbitrary string from the peer.
            ClientError::InvalidAnswer(format!(
                "unexpected JSON at line {}, column {}",
                err.line(),
                err.column()
            ))
        })
    }
}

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
    max_time: Duration,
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
            connection,
            max_time: MAX_ANSWER_TIME,
            peer_key: peer_key.to_string(),
        })
    }

    /// Wait for another time than two minutes. Outputs get ten times as long.
    #[must_use]
    pub fn max_time(mut self, limit: Duration) -> Self {
        self.max_time = limit;
        self
    }

    /// Jobs of the other Guild that are open to this one.
    pub async fn jobs(&self) -> Result<Vec<JobStatus>> {
        self.get("/v1/jobs").await
    }

    /// Read the list of verified outputs and the publication report after closure.
    pub async fn job(&self, job_id: &str) -> Result<PeerJobStatus> {
        if !hearth_core::names::is_lower_hex(job_id, 32) {
            return Err(ClientError::InvalidAnswer("malformed job ID".into()));
        }
        let status: PeerJobStatus = self.get(&format!("/v1/jobs/{job_id}")).await?;
        if status.job.job_id != job_id {
            return Err(ClientError::InvalidAnswer(
                "status of a different job".into(),
            ));
        }
        Ok(status)
    }

    pub async fn manifest(&self, job_id: &str) -> Result<SignedManifest> {
        self.get(&format!("/v1/jobs/{job_id}/manifest")).await
    }

    /// One page. Follow the signed account and ask again until no new entry arrives.
    pub async fn account(&self, after: u64) -> Result<SignedAccount> {
        Ok(self.account_with_size(after).await?.0)
    }

    /// Include the size of the verified body so a caller can bound a whole visit.
    pub async fn account_with_size(&self, after: u64) -> Result<(SignedAccount, usize)> {
        let path = format!("/v1/account?after={after}");
        let answer = self
            .ask(Method::GET, &path, vec![], Transfer::Message)
            .await?;
        let bytes = answer.body.len();
        Ok((answer.json()?, bytes))
    }

    /// A signed 204 means there is no work for this worker right now.
    pub async fn request_lease(&self, ask: &PeerLeaseRequest) -> Result<Option<Lease>> {
        let body = serde_json::to_vec(ask)?;
        let answer = self
            .ask(Method::POST, &lease_path()?, body, Transfer::Message)
            .await?;
        if answer.status == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        answer.json().map(Some)
    }

    pub async fn renew_lease(&self, lease_id: &str) -> Result<DateTime<Utc>> {
        let path = format!("/v1/leases/{lease_id}/renew");
        let answer = self
            .ask(Method::POST, &path, vec![], Transfer::Message)
            .await?;
        Ok(answer.json::<Renewal>()?.expires_at)
    }

    pub async fn release_lease(&self, lease_id: &str) -> Result<()> {
        let path = format!("/v1/leases/{lease_id}/release");
        self.ask(Method::POST, &path, vec![], Transfer::Message)
            .await?
            .expect(StatusCode::NO_CONTENT)?;
        Ok(())
    }

    pub async fn store_output(&self, lease_id: &str, output: Vec<u8>) -> Result<String> {
        let path = format!("/v1/leases/{lease_id}/output");
        let answer = self
            .ask(Method::PUT, &path, output, Transfer::Upload)
            .await?;
        Ok(answer.json::<StoredOutput>()?.sha256)
    }

    /// The caller checks the digest against the lease.
    pub async fn output_to_score(&self, lease_id: &str) -> Result<Vec<u8>> {
        self.output_to_score_with_limit(lease_id, MAX_OUTPUT_BYTES)
            .await
    }

    /// Stop reading at the smaller of the caller's ceiling and the protocol maximum.
    pub async fn output_to_score_with_limit(
        &self,
        lease_id: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>> {
        let path = format!("/v1/leases/{lease_id}/output");
        self.ask(Method::GET, &path, vec![], Transfer::Download(max_bytes))
            .await?
            .expect(StatusCode::OK)
    }

    pub async fn submit_receipt(&self, receipt: &ShardReceipt) -> Result<()> {
        let path = format!("/v1/leases/{}/receipt", receipt.lease_id);
        let body = serde_json::to_vec(receipt)?;
        self.ask(Method::POST, &path, body, Transfer::Message)
            .await?
            .expect(StatusCode::NO_CONTENT)?;
        Ok(())
    }

    pub(crate) async fn control<T: DeserializeOwned>(
        &self,
        route: &str,
        message: &impl serde::Serialize,
    ) -> Result<T> {
        let nonce = getrandom::u64().map_err(ClientError::Random)?;
        let path = format!("/v1/devices/{route}?nonce={nonce:016x}");
        self.ask(
            Method::POST,
            &path,
            serde_json::to_vec(message)?,
            Transfer::Control,
        )
        .await?
        .json()
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.ask(Method::GET, path, vec![], Transfer::Message)
            .await?
            .json()
    }

    /// Check the answer before interpreting even its status.
    async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
        transfer: Transfer,
    ) -> Result<Answer> {
        let time = match transfer {
            Transfer::Message | Transfer::Control => self.max_time,
            Transfer::Upload | Transfer::Download(_) => self.max_time.saturating_mul(10),
        };
        let (question, response) = self.connection.ask(method, path, body, Some(time)).await?;
        let status = response.status();
        let unproven = |message: String| ClientError::Unproven { status, message };
        let signature = response.headers().get(SIGNATURE_HEADER).cloned();
        let signature = signature.as_ref().and_then(|text| text.to_str().ok());
        let limit = match transfer {
            Transfer::Download(max) if status.is_success() => max.min(MAX_OUTPUT_BYTES),
            Transfer::Control => 256 * 1024,
            _ => MAX_ANSWER_BYTES,
        };
        let body = match read(response, limit).await {
            Err(ClientError::TooLarge(_)) => {
                return Err(unproven("the answer is too long to check".to_string()));
            }
            Err(ClientError::Transport(err)) if !err.is_timeout() => {
                return Err(unproven(format!("cannot read the answer: {err}")));
            }
            body => body?,
        };
        let payload = answer_payload(&question, status.as_u16(), &body);
        let proof = verify_signature(&self.peer_key, &payload, signature.unwrap_or_default());
        if status.is_success() {
            proof.map_err(|err| unproven(err.to_string()))?;
            return Ok(Answer { status, body });
        }
        Err(match proof {
            Ok(()) if status.is_client_error() || status.is_server_error() => {
                let message = checked_reason(&body).map_err(|_| {
                    ClientError::InvalidAnswer(format!("unreadable refusal (HTTP {status})"))
                })?;
                ClientError::Refused { status, message }
            }
            Ok(()) => ClientError::InvalidAnswer(format!("unexpected HTTP status {status}")),
            Err(_) => unproven(reason(&body)),
        })
    }
}
