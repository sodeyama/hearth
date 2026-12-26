//! Signed HTTP requests to one broker (RFC-0002 §7).

use std::time::Duration;

use chrono::Utc;
use hearth_core::SecretKey;
use reqwest::{Method, Response, StatusCode};
use thiserror::Error;

use crate::api::ErrorBody;
use crate::auth::{MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, request_payload};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest silence tolerated while waiting for or reading a response.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// Largest explanation of a refusal.
const MAX_ERROR_BYTES: usize = 64 * 1024;
const LONG_REASON: &str = "the reason is too long";

/// Why a call to a broker failed.
#[derive(Debug, Error)]
pub enum ClientError {
    /// The broker understood the request and said no.
    #[error("{message} (HTTP {status})")]
    Refused { status: StatusCode, message: String },
    #[error("cannot reach the broker: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("the broker sent an unexpected response: {0}")]
    Protocol(#[from] serde_json::Error),
    /// A signed answer whose status or body makes no sense for this request.
    #[error("cannot use the answer signed by the peer: {0}")]
    InvalidAnswer(String),
    #[error("the broker sent more than {0} bytes")]
    TooLarge(usize),
    /// Nothing proves that the peer gave this answer. It counts as none, whatever it says,
    /// and the request may have succeeded.
    #[error("not signed by this peer: {message} (HTTP {status})")]
    Unproven { status: StatusCode, message: String },
    #[error("the system has no random numbers: {0}")]
    Random(getrandom::Error),
}

impl ClientError {
    /// Whether the same call may succeed later: the network or the broker
    /// itself failed, or somebody else answered, as opposed to the broker refusing.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Transport(_) | Self::Unproven { .. } | Self::InvalidAnswer(_) => true,
            Self::Refused { status, .. } => status.as_u16() >= 500,
            Self::Protocol(_) | Self::TooLarge(_) | Self::Random(_) => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, ClientError>;

/// Two machines can ask in the same millisecond. Without the nonce they
/// would get the same lease.
pub fn lease_path() -> Result<String> {
    let nonce = getrandom::u64().map_err(ClientError::Random)?;
    Ok(format!("/v1/leases?nonce={nonce:016x}"))
}

/// Where to send requests, and in whose name.
#[derive(Debug, Clone)]
pub struct Connection {
    http: reqwest::Client,
    base_url: String,
    /// Domain of the Guild that the broker belongs to.
    guild: String,
    /// What the broker knows the caller as.
    caller: String,
    key: SecretKey,
}

impl Connection {
    pub fn new(base_url: &str, guild: &str, caller: String, key: SecretKey) -> Result<Self> {
        // A redirect would send a signature made for one URL to another.
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            guild: guild.to_string(),
            caller,
            key,
        })
    }

    pub async fn get(&self, path: &str) -> Result<Response> {
        self.send(Method::GET, path, Vec::new()).await
    }

    /// Send a request and return the response if the broker agreed.
    pub async fn send(&self, method: Method, path: &str, body: Vec<u8>) -> Result<Response> {
        let (_, response) = self.ask(method, path, body, None).await?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let message = match read(response, MAX_ERROR_BYTES).await {
            Ok(body) => reason(&body),
            Err(ClientError::TooLarge(_)) => LONG_REASON.to_string(),
            Err(err) => return Err(err),
        };
        Err(ClientError::Refused { status, message })
    }

    /// Send a request. Returns its signature, and the response even if it is a refusal.
    pub async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
        max_time: Option<Duration>,
    ) -> Result<(String, Response)> {
        let timestamp_ms = Utc::now().timestamp_millis();
        let payload = request_payload(
            &self.guild,
            &self.caller,
            method.as_str(),
            path,
            timestamp_ms,
            &body,
        );
        let signature = self.key.sign(&payload);
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base_url));
        if let Some(limit) = max_time {
            request = request.timeout(limit);
        }
        let response = request
            .header(MEMBER_HEADER, &self.caller)
            .header(TIMESTAMP_HEADER, timestamp_ms)
            .header(SIGNATURE_HEADER, &signature)
            .body(body)
            .send()
            .await?;
        Ok((signature, response))
    }
}

/// Why a broker refused, from the body of its answer. It may end up in a log, so it
/// is never as long as other answers may be.
pub fn reason(body: &[u8]) -> String {
    if body.len() > MAX_ERROR_BYTES {
        return LONG_REASON.to_string();
    }
    checked_reason(body).unwrap_or_else(|_| "the broker gave no reason".to_string())
}

/// Check a signed refusal before relying on it, even if its reason is too long to show.
pub fn checked_reason(body: &[u8]) -> serde_json::Result<String> {
    let ErrorBody { error } = serde_json::from_slice(body)?;
    Ok(if body.len() > MAX_ERROR_BYTES {
        LONG_REASON.to_string()
    } else {
        error
    })
}

/// Read a body, but not more than `limit` bytes of it.
pub async fn read(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            return Err(ClientError::TooLarge(limit));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
