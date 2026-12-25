//! Signed HTTP calls to a broker.

use chrono::{DateTime, Utc};
use hearth_core::ShardReceipt;
use reqwest::{Method, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::api::{
    JobStatus, Lease, LeaseRequest, MAX_OUTPUT_BYTES, MemberStatus, PublicationClaim, Renewal,
    StoredOutput, SubmitJob,
};
use crate::auth::manifest_payload;
use crate::connection::{ClientError, Connection, Result, read};
use crate::credentials::Credentials;

/// A member's connection to one broker.
#[derive(Debug, Clone)]
pub struct Client {
    connection: Connection,
    credentials: Credentials,
}

impl Client {
    /// Create a client for the broker at `base_url`, such as
    /// `https://broker.example`.
    pub fn new(base_url: &str, credentials: Credentials) -> Result<Self> {
        let Credentials { identity, key } = &credentials;
        let guild = &identity.guild_domain;
        let connection = Connection::new(base_url, guild, identity.canonical_id(), key.clone())?;
        Ok(Self {
            connection,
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
        // Two machines of one member can ask in the same millisecond. Without the nonce,
        // one request would be a copy of the other, and both would get the same lease.
        let nonce = getrandom::u64().map_err(ClientError::Random)?;
        let path = format!("/v1/leases?nonce={nonce:016x}");
        let response = self.post_json(&path, offer).await?;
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
        let response = self.connection.send(Method::PUT, &path, output).await?;
        let stored: StoredOutput = json(response).await?;
        Ok(stored.sha256)
    }

    /// Download the output that a lease is about. The caller checks its digest.
    pub async fn output_to_score(&self, lease_id: &str) -> Result<Vec<u8>> {
        let response = self.get(&format!("/v1/leases/{lease_id}/output")).await?;
        read(response, MAX_OUTPUT_BYTES).await
    }

    pub async fn submit_receipt(&self, receipt: &ShardReceipt) -> Result<()> {
        let path = format!("/v1/leases/{}/receipt", receipt.lease_id);
        self.post_json(&path, receipt).await?;
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Response> {
        self.connection.get(path).await
    }

    async fn post(&self, path: &str) -> Result<Response> {
        self.connection.send(Method::POST, path, Vec::new()).await
    }

    async fn post_json(&self, path: &str, body: &impl Serialize) -> Result<Response> {
        let body = serde_json::to_vec(body)?;
        self.connection.send(Method::POST, path, body).await
    }
}

async fn json<T: DeserializeOwned>(response: Response) -> Result<T> {
    // Not `Response::json`, which would report bad JSON as a network failure.
    Ok(serde_json::from_slice(&response.bytes().await?)?)
}
