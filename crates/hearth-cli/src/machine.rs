use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use crate::remote::{self, Connection};
use hearth_client::api::JobStatus;
use hearth_client::{Client, ClientError};
use hearth_core::load_manifest;
use serde_json::{Value, json};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Failure {
    Input,
    Unavailable,
    Offline,
    InvalidResponse,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Input => "invalid_input",
            Self::Unavailable => "unavailable",
            Self::Offline => "offline",
            Self::InvalidResponse => "invalid_response",
        }
    }
    pub fn exit(self) -> ExitCode {
        let _ = emit(json!({"ok":false,"error":self.code(),"retryable":self==Self::Offline}));
        ExitCode::from(match self {
            Self::Input => 2,
            Self::Unavailable => 3,
            Self::Offline => 4,
            Self::InvalidResponse => 5,
        })
    }
}

impl From<ClientError> for Failure {
    fn from(err: ClientError) -> Self {
        match err {
            ClientError::Refused { status, .. } if status.is_client_error() => Self::Unavailable,
            ClientError::Refused { status, .. } if status.is_server_error() => Self::Offline,
            ClientError::Transport(_) => Self::Offline,
            _ => Self::InvalidResponse,
        }
    }
}

pub async fn bounded<T>(
    request: impl Future<Output = Result<T, ClientError>>,
) -> Result<T, Failure> {
    tokio::time::timeout(Duration::from_secs(10), request)
        .await
        .map_err(|_| Failure::Offline)?
        .map_err(Into::into)
}

pub fn emit(mut value: Value) -> io::Result<()> {
    value["version"] = 1.into();
    let mut out = io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()
}

pub(crate) fn result(value: Value) -> ExitCode {
    match emit(value) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

pub fn validate(file: &Path) -> ExitCode {
    let Ok(manifest) = load_manifest(file) else {
        return Failure::Input.exit();
    };
    result(json!({"ok":true, "manifest":{
        "primitive":manifest.workload.primitive,
        "shards":manifest.shard_count(), "peers":manifest.scheduling.peers,
        "estimated_ncu":manifest.estimated_ncu(), "license":manifest.metadata.license,
    }}))
}

pub fn job(job: &JobStatus) -> Value {
    json!({"id":job.job_id,"state":remote::state(job),"shards":job.shards,
      "given_up":job.given_up,"submitted_at":job.submitted_at,"closed_at":job.closed_at,
      "artifact_ready":job.artifact_sha256.is_some(),
      "escrow":{"status":job.escrow.status,"locked_ncu":job.escrow.locked_ncu,
        "deadline":job.escrow.deadline,"reported":job.escrow.claim.is_some(),
        "problem":job.escrow.problem.is_some()},
      "assignment":null,"assignment_reason":"unsupported"})
}

async fn observe(client: &Client, id: Option<String>) -> Result<Value, Failure> {
    if let Some(id) = id {
        let current = bounded(client.own_job(&id)).await?;
        return Ok(json!({"ok":true,"job":job(&current)}));
    }
    let jobs = bounded(client.own_jobs()).await?;
    Ok(json!({"ok":true,"jobs":jobs.iter().map(job).collect::<Vec<_>>()}))
}

pub enum Query {
    Balance,
    Status(Option<String>),
}

pub fn read(connection: Connection, query: Query) -> ExitCode {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Failure::Offline.exit();
    };
    let value = runtime.block_on(async {
        let client = connection.open().map_err(|_| Failure::Unavailable)?;
        let response = match query {
            Query::Balance => {
                let m = bounded(client.own_balance()).await?;
                Ok(json!({"ok": true, "balance": {
                    "balance_ncu": m.balance_ncu, "reserved_ncu": m.reserved_ncu,
                    "open_cases": m.open_cases, "suspended": m.suspended
                }}))
            }
            Query::Status(id) => observe(&client, id).await,
        };
        if !connection.still_current(&client) {
            return Err(Failure::Unavailable);
        }
        response
    });
    match value {
        Ok(value) => result(value),
        Err(e) => e.exit(),
    }
}
