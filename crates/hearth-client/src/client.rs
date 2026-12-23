//! Signed HTTP calls to a broker.

use std::time::Duration;

use chrono::{DateTime, Utc};
use hearth_core::ShardReceipt;
use reqwest::{Method, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::api::{
    ErrorBody, JobStatus, Lease, LeaseRequest, MAX_OUTPUT_BYTES, MemberStatus, PublicationClaim,
    Renewal, StoredOutput, SubmitJob,
};
use crate::auth::{
    MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, manifest_payload, request_payload,
};
use crate::credentials::Credentials;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest silence tolerated while waiting for or reading a response.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// Why a call to the broker failed.
#[derive(Debug, Error)]
pub enum ClientError {
    /// The broker understood the request and said no.
    #[error("{message} (HTTP {status})")]
    Refused { status: StatusCode, message: String },
    #[error("cannot reach the broker: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("the broker sent an unexpected response: {0}")]
    Protocol(#[from] serde_json::Error),
    #[error("the broker sent more than {0} bytes")]
    TooLarge(usize),
}

impl ClientError {
    /// Whether the same call may succeed later: the network or the broker
    /// itself failed, as opposed to the broker refusing.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Refused { status, .. } => status.is_server_error(),
            Self::Protocol(_) | Self::TooLarge(_) => false,
        }
    }
}

type Result<T> = std::result::Result<T, ClientError>;

/// A member's connection to one broker.
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    base_url: String,
    credentials: Credentials,
}

impl Client {
    /// Create a client for the broker at `base_url`, such as
    /// `https://broker.example`.
    pub fn new(base_url: &str, credentials: Credentials) -> Result<Self> {
        // A redirect would send a signature made for one URL to another.
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            credentials,
        })
    }

    #[must_use]
    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    pub async fn member_status(&self) -> Result<MemberStatus> {
        json(self.get("/v1/members/me").await?).await
    }

    /// Sign and submit a manifest.
    pub async fn submit_job(&self, manifest: String) -> Result<JobStatus> {
        let guild = &self.credentials.identity.guild_domain;
        let signature = self
            .credentials
            .key
            .sign(&manifest_payload(guild, &manifest));
        let body = SubmitJob {
            manifest,
            signature,
        };
        json(self.post_json("/v1/jobs", &body).await?).await
    }

    pub async fn jobs(&self) -> Result<Vec<JobStatus>> {
        json(self.get("/v1/jobs").await?).await
    }

    pub async fn job(&self, job_id: &str) -> Result<JobStatus> {
        json(self.get(&format!("/v1/jobs/{job_id}")).await?).await
    }

    pub async fn cancel_job(&self, job_id: &str) -> Result<JobStatus> {
        json(self.post(&format!("/v1/jobs/{job_id}/cancel")).await?).await
    }

    /// Open the artifact of a closed job for streaming.
    pub async fn artifact(&self, job_id: &str) -> Result<Response> {
        self.get(&format!("/v1/jobs/{job_id}/artifact")).await
    }

    pub async fn claim_publication(
        &self,
        job_id: &str,
        claim: &PublicationClaim,
    ) -> Result<JobStatus> {
        let path = format!("/v1/jobs/{job_id}/publication");
        json(self.post_json(&path, claim).await?).await
    }

    /// Ask for work. `None` means there is none for this worker right now.
    pub async fn request_lease(&self, offer: &LeaseRequest) -> Result<Option<Lease>> {
        let response = self.post_json("/v1/leases", offer).await?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        json(response).await.map(Some)
    }

    /// Extend a lease and return its new expiry.
    pub async fn renew_lease(&self, lease_id: &str) -> Result<DateTime<Utc>> {
        let response = self.post(&format!("/v1/leases/{lease_id}/renew")).await?;
        let renewal: Renewal = json(response).await?;
        Ok(renewal.expires_at)
    }

    pub async fn release_lease(&self, lease_id: &str) -> Result<()> {
        self.post(&format!("/v1/leases/{lease_id}/release")).await?;
        Ok(())
    }

    /// Upload a shard's output and return the digest the broker computed.
    pub async fn store_output(&self, lease_id: &str, output: Vec<u8>) -> Result<String> {
        let path = format!("/v1/leases/{lease_id}/output");
        let response = self.send(Method::PUT, &path, output).await?;
        let stored: StoredOutput = json(response).await?;
        Ok(stored.sha256)
    }

    /// Download the output that a lease is about. The caller checks its digest.
    pub async fn output_to_score(&self, lease_id: &str) -> Result<Vec<u8>> {
        let mut response = self.get(&format!("/v1/leases/{lease_id}/output")).await?;
        let mut output = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if output.len() + chunk.len() > MAX_OUTPUT_BYTES {
                return Err(ClientError::TooLarge(MAX_OUTPUT_BYTES));
            }
            output.extend_from_slice(&chunk);
        }
        Ok(output)
    }

    pub async fn submit_receipt(&self, receipt: &ShardReceipt) -> Result<()> {
        let path = format!("/v1/leases/{}/receipt", receipt.lease_id);
        self.post_json(&path, receipt).await?;
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Response> {
        self.send(Method::GET, path, Vec::new()).await
    }

    async fn post(&self, path: &str) -> Result<Response> {
        self.send(Method::POST, path, Vec::new()).await
    }

    async fn post_json(&self, path: &str, body: &impl Serialize) -> Result<Response> {
        self.send(Method::POST, path, serde_json::to_vec(body)?)
            .await
    }

    async fn send(&self, method: Method, path: &str, body: Vec<u8>) -> Result<Response> {
        let Credentials { identity, key } = &self.credentials;
        let member_id = identity.canonical_id();
        let timestamp_ms = Utc::now().timestamp_millis();
        let payload = request_payload(
            &identity.guild_domain,
            &member_id,
            method.as_str(),
            path,
            timestamp_ms,
            &body,
        );
        let response = self
            .http
            .request(method, format!("{}{path}", self.base_url))
            .header(MEMBER_HEADER, member_id)
            .header(TIMESTAMP_HEADER, timestamp_ms)
            .header(SIGNATURE_HEADER, key.sign(&payload))
            .body(body)
            .send()
            .await?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        let body = response.bytes().await?;
        let message = match serde_json::from_slice::<ErrorBody>(&body) {
            Ok(body) => body.error,
            Err(_) => "the broker gave no reason".to_string(),
        };
        Err(ClientError::Refused { status, message })
    }
}

async fn json<T: DeserializeOwned>(response: Response) -> Result<T> {
    // Not `Response::json`, which would report bad JSON as a network failure.
    Ok(serde_json::from_slice(&response.bytes().await?)?)
}
