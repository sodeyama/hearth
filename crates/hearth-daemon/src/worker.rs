//! Pull-based worker: lease a shard, run it, upload the result, repeat.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use hearth_client::api::{Lease, LeaseRequest};
use hearth_client::auth::sha256_hex;
use hearth_client::{Client, ClientError, Credentials, StatusCode};
use hearth_core::{ShardReceipt, WorkloadPrimitive};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use crate::config::ConfigError;
use crate::inputs::{InputError, InputStore};
use crate::mlx::MlxRuntime;
use crate::runner::{DRY_RUN_RUNTIME, DryRunner, Runner, RunnerError, ShardScores};
use crate::text::TextRunner;
use crate::vllm::VllmRuntime;

/// Longest pause between attempts while the broker is unreachable.
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Shortest pause between two renewals of a lease.
const MIN_RENEWAL_PAUSE: Duration = Duration::from_millis(100);

/// Runtime references and what executes them, in order of preference.
type Runners = Vec<(String, Box<dyn Runner>)>;

/// Contents of `worker.toml`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    /// URL of the Guild's broker.
    pub broker: String,
    /// Identity file, relative to this configuration file.
    pub identity: PathBuf,
    /// Holds runtimes, models, and datasets, relative to this configuration
    /// file. Workers must not share it.
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    /// Memory to offer. Jobs that need more, and models that are larger, are
    /// not run.
    pub vram_gb: u32,
    /// Primitives to accept. Empty means all of them.
    #[serde(default)]
    pub primitives: Vec<WorkloadPrimitive>,
    /// Seconds between requests while there is nothing to do.
    #[serde(default = "default_poll_secs")]
    pub poll_secs: u32,
    /// Runtimes this machine may run, in order of preference. Nothing else is
    /// ever started, whatever the broker asks for.
    pub runtimes: Vec<RuntimeConfig>,
}

const fn default_poll_secs() -> u32 {
    15
}

fn default_data_dir() -> PathBuf {
    "worker-data".into()
}

/// Which runner serves a runtime.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    pub reference: String,
    pub runner: RunnerKind,
}

/// Runners built into `hearthd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunnerKind {
    DryRun,
    MlxLm,
    Vllm,
}

impl RunnerKind {
    /// The one runtime that this runner serves.
    #[must_use]
    pub fn reference(self) -> String {
        match self {
            Self::DryRun => DRY_RUN_RUNTIME.to_string(),
            Self::MlxLm => MlxRuntime::reference(),
            Self::Vllm => VllmRuntime::reference(),
        }
    }
}

impl WorkerConfig {
    /// Load a configuration file.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|err| ConfigError::Read(path.to_path_buf(), err))?;
        let mut config: Self =
            toml::from_str(&text).map_err(|err| ConfigError::Parse(path.to_path_buf(), err))?;
        if let Some(base) = path.parent() {
            config.identity = base.join(&config.identity);
            config.data_dir = base.join(&config.data_dir);
        }
        Ok(config)
    }

    pub(crate) fn runners(&self) -> Result<Runners, WorkerError> {
        let invalid = |message| Err(ConfigError::Invalid(message).into());
        if self.runtimes.is_empty() {
            return invalid("list at least one runtime this worker may run".to_string());
        }
        let mut runners = Runners::new();
        for RuntimeConfig { reference, runner } in &self.runtimes {
            let served = runner.reference();
            if *reference != served {
                return invalid(format!(
                    "this runner only serves '{served}', not '{reference}'"
                ));
            }
            let memory_bytes = u64::from(self.vram_gb) << 30;
            let inputs = || InputStore::new(self.data_dir.clone());
            let missing = || {
                invalid(format!(
                    "'{served}' is not installed; run `hearthd runtime install`"
                ))
            };
            let runner: Box<dyn Runner> = match runner {
                RunnerKind::DryRun => Box::new(DryRunner),
                RunnerKind::MlxLm => {
                    let runtime = MlxRuntime::new(&self.data_dir);
                    if !runtime.is_installed() {
                        return missing();
                    }
                    Box::new(TextRunner::new(runtime, inputs()?, memory_bytes))
                }
                RunnerKind::Vllm => {
                    let runtime = VllmRuntime::new(&self.data_dir, self.vram_gb);
                    if !runtime.is_installed() {
                        return missing();
                    }
                    Box::new(TextRunner::new(runtime, inputs()?, memory_bytes))
                }
            };
            runners.push((served, runner));
        }
        Ok(runners)
    }
}

/// Why a worker stopped.
#[derive(Debug, Error)]
pub enum WorkerError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Credentials(#[from] hearth_client::CredentialsError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error(transparent)]
    Inputs(#[from] InputError),
}

/// Why a leased shard was not completed.
#[derive(Debug, Error)]
enum ShardError {
    #[error("the broker leased a runtime this worker does not serve")]
    UnknownRuntime,
    #[error("the runner failed: {0}")]
    Runner(#[from] RunnerError),
    #[error("the broker sent another output than the one to score")]
    WrongOutput,
    #[error("the lease was lost")]
    LeaseLost,
    #[error("the worker is shutting down")]
    ShuttingDown,
    #[error(transparent)]
    Client(#[from] ClientError),
}

/// A worker connected to one broker.
pub struct Worker {
    client: Client,
    runners: Runners,
    vram_gb: u32,
    primitives: Vec<WorkloadPrimitive>,
    poll: Duration,
}

impl Worker {
    /// Build a worker from its configuration.
    pub fn from_config(config: &WorkerConfig) -> Result<Self, WorkerError> {
        let credentials = Credentials::load(&config.identity)?;
        Ok(Self {
            client: Client::new(&config.broker, credentials)?,
            runners: config.runners()?,
            vram_gb: config.vram_gb,
            primitives: config.primitives.clone(),
            poll: Duration::from_secs(config.poll_secs.max(1).into()),
        })
    }

    /// Build a worker that serves `runtime` with a custom runner.
    #[must_use]
    pub fn with_runner(client: Client, runtime: &str, runner: Box<dyn Runner>) -> Self {
        Self {
            client,
            runners: vec![(runtime.to_string(), runner)],
            vram_gb: u32::MAX,
            primitives: Vec::new(),
            poll: Duration::from_secs(default_poll_secs().into()),
        }
    }

    /// Work until `shutdown` is cancelled. With `drain`, also stop as soon as
    /// the broker has nothing for this worker.
    ///
    /// Network failures are retried. Only a broker that does not recognize
    /// this member ends the loop with an error.
    pub async fn run(&self, shutdown: &CancellationToken, drain: bool) -> Result<(), WorkerError> {
        let offer = LeaseRequest {
            runtimes: self.runners.iter().map(|(name, _)| name.clone()).collect(),
            vram_gb: self.vram_gb,
            primitives: self.primitives.clone(),
        };
        let mut backoff = Duration::from_secs(1);
        while !shutdown.is_cancelled() {
            let pause = match self.client.request_lease(&offer).await {
                Ok(Some(lease)) => {
                    backoff = Duration::from_secs(1);
                    if self.process(&lease, shutdown).await {
                        continue;
                    }
                    // Do not spin on a shard that fails immediately.
                    Duration::from_secs(1)
                }
                Ok(None) if drain => break,
                Ok(None) => {
                    backoff = Duration::from_secs(1);
                    self.poll
                }
                Err(ClientError::Refused { status, message })
                    if status == StatusCode::UNAUTHORIZED =>
                {
                    return Err(ClientError::Refused { status, message }.into());
                }
                Err(err) => {
                    tracing::warn!("cannot get work, retrying in {backoff:?}: {err}");
                    let pause = backoff;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    pause
                }
            };
            tokio::select! {
                () = shutdown.cancelled() => {}
                () = sleep(pause) => {}
            }
        }
        Ok(())
    }

    /// Run one shard. Returns whether its result was submitted.
    async fn process(&self, lease: &Lease, shutdown: &CancellationToken) -> bool {
        let (job, shard) = (&lease.job_id, lease.shard_index);
        tracing::info!(job, shard, runtime = lease.runtime, "running shard");
        let outcome = tokio::select! {
            biased;
            result = self.complete(lease) => result,
            () = self.keep_alive(lease) => Err(ShardError::LeaseLost),
            () = shutdown.cancelled() => Err(ShardError::ShuttingDown),
        };
        let Err(err) = outcome else {
            tracing::info!(job, shard, "submitted result");
            return true;
        };
        tracing::warn!(job, shard, "shard not completed: {err}");
        if !matches!(err, ShardError::LeaseLost)
            && let Err(err) = self.client.release_lease(&lease.lease_id).await
        {
            // Not fatal: the lease expires on its own.
            tracing::debug!(job, shard, "could not release the lease: {err}");
        }
        false
    }

    async fn complete(&self, lease: &Lease) -> Result<(), ShardError> {
        let (_, runner) = self
            .runners
            .iter()
            .find(|(runtime, _)| *runtime == lease.runtime)
            .ok_or(ShardError::UnknownRuntime)?;
        let (output_sha256, metrics, scores) = match &lease.output_to_score {
            None => {
                let output = runner.run(lease).await?;
                let stored = retry(|| {
                    self.client
                        .store_output(&lease.lease_id, output.bytes.clone())
                });
                (stored.await?, output.metrics, vec![])
            }
            Some(expected) => {
                let output = retry(|| self.client.output_to_score(&lease.lease_id)).await?;
                if sha256_hex(&output) != *expected {
                    return Err(ShardError::WrongOutput);
                }
                let ShardScores { metrics, scores } = runner.score(lease, &output).await?;
                (expected.clone(), metrics, scores)
            }
        };
        let Credentials { identity, key } = self.client.credentials();
        let receipt = ShardReceipt {
            lease_id: lease.lease_id.clone(),
            job_id: lease.job_id.clone(),
            shard_index: lease.shard_index,
            worker: identity.clone(),
            runtime: lease.runtime.clone(),
            output_sha256,
            metrics,
            scores,
            signature: String::new(),
        }
        .signed(key);
        retry(|| self.client.submit_receipt(&receipt)).await?;
        Ok(())
    }

    /// Renew the lease for as long as the broker allows. Completes when the
    /// lease is lost.
    async fn keep_alive(&self, lease: &Lease) {
        let mut expires_at = lease.expires_at;
        loop {
            sleep(renewal_pause(expires_at)).await;
            match self.client.renew_lease(&lease.lease_id).await {
                Ok(renewed) => expires_at = renewed,
                Err(err) if err.is_transient() && Utc::now() < expires_at => {
                    tracing::warn!("cannot renew the lease, will retry: {err}");
                }
                Err(_) => return,
            }
        }
    }
}

/// A third of the remaining time leaves room for two more attempts.
fn renewal_pause(expires_at: DateTime<Utc>) -> Duration {
    let remaining = (expires_at - Utc::now()).to_std().unwrap_or_default();
    (remaining / 3).max(MIN_RENEWAL_PAUSE)
}

/// Repeat a call through transient failures. The caller bounds the total time
/// by racing this against the lease.
async fn retry<T, F>(call: impl Fn() -> F) -> Result<T, ClientError>
where
    F: Future<Output = Result<T, ClientError>>,
{
    let mut backoff = Duration::from_secs(1);
    loop {
        match call().await {
            Err(err) if err.is_transient() => {
                tracing::warn!("broker call failed, retrying in {backoff:?}: {err}");
                sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::Running;
    use hearth_core::{SecretKey, ShardOutput, parse_manifest_toml};

    struct MustNotRun;

    impl Runner for MustNotRun {
        fn run<'a>(&'a self, _: &'a Lease) -> Running<'a, ShardOutput> {
            panic!("started a runtime the operator did not allow");
        }

        fn score<'a>(&'a self, _: &'a Lease, _: &'a [u8]) -> Running<'a, ShardScores> {
            panic!("started a runtime the operator did not allow");
        }
    }

    #[tokio::test]
    async fn a_broker_cannot_choose_a_runtime_outside_the_allowlist() {
        let key = SecretKey::from_seed([1; 32]);
        let credentials = Credentials::new("github:bob", "guild.test.example", key);
        let client = Client::new("http://127.0.0.1:1", credentials).unwrap();
        let worker = Worker::with_runner(client, DRY_RUN_RUNTIME, Box::new(MustNotRun));

        let example = include_str!("../../../examples/dry-run.hearth.toml");
        let lease = Lease {
            lease_id: "lease".to_string(),
            job_id: "job".to_string(),
            shard_index: 0,
            items_start: 0,
            items_end: 1,
            runtime: format!("evil@sha256:{}", "0".repeat(64)),
            workload: parse_manifest_toml(example).unwrap().workload,
            output_to_score: None,
            completions_to_score: vec![],
            max_output_bytes: hearth_client::api::MAX_OUTPUT_BYTES,
            quoted_ncu: 0.5,
            expires_at: Utc::now() + chrono::Duration::minutes(5),
        };
        let result = worker.complete(&lease).await;
        assert!(matches!(result, Err(ShardError::UnknownRuntime)));
    }
}
