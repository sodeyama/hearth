//! Signed HTTP requests to one broker (RFC-0002 §7).

use std::time::Duration;

use chrono::Utc;
use hearth_core::{SecretKey, SignatureError};
use reqwest::{Method, Response, StatusCode};
use thiserror::Error;

use crate::api::ErrorBody;
use crate::auth::{MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, request_payload};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest silence tolerated while waiting for or reading a response.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// Largest explanation of a refusal.
const MAX_ERROR_BYTES: usize = 64 * 1024;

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
    #[error("the broker sent more than {0} bytes")]
    TooLarge(usize),
    /// Somebody else answered, or the key in the configuration is wrong.
    #[error("the answer does not come from this peer: {0}")]
    Impostor(SignatureError),
    #[error("the system has no random numbers: {0}")]
    Random(getrandom::Error),
}

impl ClientError {
    /// Whether the same call may succeed later: the network or the broker
    /// itself failed, as opposed to the broker refusing.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Refused { status, .. } => status.is_server_error(),
            Self::Protocol(_) | Self::TooLarge(_) | Self::Impostor(_) | Self::Random(_) => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, ClientError>;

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
    max_time: Option<Duration>,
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
            max_time: None,
        })
    }

    /// Give up on a request unless its response is there in full by then.
    pub fn max_time(mut self, limit: Duration) -> Self {
        self.max_time = Some(limit);
        self
    }

    pub async fn get(&self, path: &str) -> Result<Response> {
        self.send(Method::GET, path, Vec::new()).await
    }

    /// Send a request and return the response if the broker agreed.
    pub async fn send(&self, method: Method, path: &str, body: Vec<u8>) -> Result<Response> {
        Ok(self.ask(method, path, body).await?.1)
    }

    /// Like [`Connection::send`], but also return the signature of the request.
    pub async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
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
        if let Some(limit) = self.max_time {
            request = request.timeout(limit);
        }
        let response = request
            .header(MEMBER_HEADER, &self.caller)
            .header(TIMESTAMP_HEADER, timestamp_ms)
            .header(SIGNATURE_HEADER, &signature)
            .body(body)
            .send()
            .await?;
        if response.status().is_success() {
            return Ok((signature, response));
        }
        let status = response.status();
        let message = match read(response, MAX_ERROR_BYTES).await {
            Ok(body) => serde_json::from_slice(&body).map(|ErrorBody { error }| error),
            Err(ClientError::TooLarge(_)) => Ok("the reason is too long".to_string()),
            Err(err) => return Err(err),
        };
        let message = message.unwrap_or_else(|_| "the broker gave no reason".to_string());
        Err(ClientError::Refused { status, message })
    }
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
