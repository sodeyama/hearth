//! Generates text with `mlx-lm` on Apple Silicon (RFC-0003 §5).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use hearth_client::api::Lease;
use hearth_core::{
    Completion, GenerationParams, Likelihood, ShardEncoder, ShardOutput, SigningPayload,
    WorkloadPrimitive, most_tokens, score, scoring_temperature,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::inputs::InputStore;
use crate::runner::{Runner, RunnerError, Running, ShardScores};
use crate::sandbox::Sandbox;

const PYTHON_VERSION: &str = "3.12.11";
const LOCKFILE: &str = include_str!("../runtimes/mlx-lm/requirements.lock");
const DRIVER: &str = include_str!("../runtimes/mlx-lm/driver.py");
/// Written last, so an interrupted installation is not mistaken for a runtime.
const MARKER: &str = "installed";

/// Most output accepted from one shard.
const MAX_OUTPUT_BYTES: u64 = 64 << 20;
/// How much of the runtime's log to keep for error messages.
const LOG_TAIL_BYTES: usize = 2_000;

/// The `mlx-lm` runtime that this build of `hearthd` defines.
#[derive(Debug, Clone)]
pub struct MlxRuntime {
    dir: PathBuf,
}

impl MlxRuntime {
    /// The runtime as installed below a worker's data directory.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        let name = format!("mlx-lm-{}", &definition_digest()[..16]);
        Self {
            dir: data_dir.join("runtimes").join(name),
        }
    }

    /// Reference for manifests and allowlists. The digest covers everything
    /// that decides what the runtime computes.
    #[must_use]
    pub fn reference() -> String {
        format!("hearth/mlx-lm@sha256:{}", definition_digest())
    }

    #[must_use]
    pub fn is_installed(&self) -> bool {
        self.dir.join(MARKER).is_file()
    }

    /// Build the runtime with `uv`, which must be on the `PATH`. Packages are
    /// checked against the lockfile, and none of their code runs.
    pub fn install(&self) -> io::Result<()> {
        if self.is_installed() {
            return Ok(());
        }
        if self.dir.exists() {
            fs::remove_dir_all(&self.dir)?;
        }
        fs::create_dir_all(&self.dir)?;
        let dir = fs::canonicalize(&self.dir)?;
        let lockfile = dir.join("requirements.lock");
        fs::write(&lockfile, LOCKFILE)?;
        fs::write(dir.join("driver.py"), DRIVER)?;

        let uv = |args: &[&str]| {
            let mut command = Command::new("uv");
            command
                .args(args)
                .arg("--no-config")
                .env("UV_PYTHON_INSTALL_DIR", dir.join("python"))
                .env("UV_PYTHON_INSTALL_BIN", "0");
            command
        };
        run(uv(&["python", "install", PYTHON_VERSION]))?;
        run(uv(&["venv", "--managed-python", "--python", PYTHON_VERSION]).arg(dir.join("env")))?;
        run(uv(&["pip", "install", "--no-deps", "--compile-bytecode"])
            .args(["--require-hashes", "--only-binary", ":all:"])
            .arg("--python")
            .arg(dir.join("env/bin/python"))
            .arg("--requirements")
            .arg(&lockfile))?;
        fs::write(dir.join(MARKER), "")
    }
}

fn definition_digest() -> String {
    let payload = SigningPayload::new("hearth/runtime/mlx-lm/v1")
        .field(PYTHON_VERSION)
        .field(LOCKFILE)
        .field(DRIVER);
    hex::encode(Sha256::digest(payload.as_bytes()))
}

fn run(mut command: impl std::borrow::BorrowMut<Command>) -> io::Result<()> {
    let command = command.borrow_mut();
    let status = command
        .status()
        .map_err(|err| io::Error::new(err.kind(), format!("cannot start uv: {err}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("uv failed with {status}")))
    }
}

/// Runs shards with an installed [`MlxRuntime`].
#[derive(Debug)]
pub struct MlxRunner {
    runtime: MlxRuntime,
    inputs: InputStore,
    max_model_bytes: u64,
}

/// First line on the driver's stdin.
#[derive(Serialize)]
struct Request<'a> {
    model: &'a Path,
    prompts: &'a [String],
    rollouts_per_prompt: u32,
    max_tokens: u32,
    temperature: f64,
    seed: u64,
    /// Texts to score. Without them, the driver writes some.
    #[serde(skip_serializing_if = "Option::is_none")]
    completions: Option<&'a [Completion]>,
}

/// Everything that the driver and the encoder need to know about a shard.
struct Shard {
    params: GenerationParams,
    prompts: Vec<String>,
    /// Empty if the job has no verifier.
    answers: Vec<f64>,
    model: PathBuf,
}

impl Shard {
    fn encoder<'a>(&'a self, lease: &'a Lease) -> ShardEncoder<'a> {
        let verifier = lease.workload.verifier.as_ref();
        ShardEncoder {
            items: lease.items_start..lease.items_end,
            rollouts_per_prompt: self.params.rollouts_per_prompt,
            verifier: verifier.zip(Some(self.answers.as_slice())),
        }
    }

    /// Have the driver write the shard's texts, or score those given.
    fn request<'a>(&'a self, lease: &Lease, completions: Option<&'a [Completion]>) -> Request<'a> {
        let params = &self.params;
        let (max_tokens, temperature) = match completions {
            Some(_) => (most_tokens(params), scoring_temperature(params)),
            None => (params.max_tokens, params.temperature),
        };
        Request {
            model: &self.model,
            prompts: &self.prompts,
            rollouts_per_prompt: params.rollouts_per_prompt,
            max_tokens,
            temperature,
            seed: shard_seed(params.seed, lease.items_start),
            completions,
        }
    }
}

impl MlxRunner {
    /// Serve shards whose model fits into `max_model_bytes`.
    #[must_use]
    pub fn new(runtime: MlxRuntime, inputs: InputStore, max_model_bytes: u64) -> Self {
        Self {
            runtime,
            inputs,
            max_model_bytes,
        }
    }

    /// Check a lease and fetch what it names.
    async fn prepare(&self, lease: &Lease) -> Result<Shard, RunnerError> {
        let workload = &lease.workload;
        if workload.primitive == WorkloadPrimitive::TrainLocalStep {
            return Err(RunnerError("mlx-lm does not train".to_string()));
        }
        let params = GenerationParams::from_workload(workload).map_err(RunnerError)?;
        let items = lease.items_start..lease.items_end;
        let (prompt_field, verifier) = (params.prompt_field.clone(), workload.verifier.clone());
        let read = move |item: &Value| {
            let prompt = item
                .get(&prompt_field)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("no text in '{prompt_field}'"))?;
            let answer = verifier
                .as_ref()
                .map(|verifier| verifier.expected_answer(item))
                .transpose()
                .map_err(|err| err.to_string())?;
            Ok((prompt.to_string(), answer))
        };
        let (prompts, answers): (Vec<_>, Vec<_>) = self
            .inputs
            .dataset_items(workload, items, read)
            .await
            .map_err(failed)?
            .into_iter()
            .unzip();
        let answers: Vec<f64> = answers.into_iter().flatten().collect();
        let model = self
            .inputs
            .model(
                &workload.model_uri,
                &workload.model_revision,
                self.max_model_bytes,
            )
            .await
            .map_err(failed)?;
        Ok(Shard {
            model: fs::canonicalize(model).map_err(failed)?,
            params,
            prompts,
            answers,
        })
    }

    async fn write(&self, lease: &Lease) -> Result<ShardOutput, RunnerError> {
        let shard = self.prepare(lease).await?;
        let stdout = self.execute(&shard.request(lease, None)).await?;
        let completions: Vec<Completion> = parse_lines(&stdout)?;
        shard.encoder(lease).encode(&completions).map_err(failed)
    }

    async fn score(&self, lease: &Lease, output: &[u8]) -> Result<ShardScores, RunnerError> {
        let shard = self.prepare(lease).await?;
        let (completions, metrics) = shard.encoder(lease).check(output).map_err(failed)?;
        let request = shard.request(lease, Some(&completions));
        let found: Vec<Likelihood> = parse_lines(&self.execute(&request).await?)?;
        if found.len() != completions.len() {
            return Err(RunnerError("the runtime skipped completions".to_string()));
        }
        let scores = found.iter().zip(&completions);
        let scores = scores.map(|(found, completion)| score(found, completion, &shard.params));
        Ok(ShardScores {
            metrics,
            scores: scores.collect(),
        })
    }

    /// Run the driver in a sandbox and return what it wrote to stdout.
    async fn execute(&self, request: &Request<'_>) -> Result<Vec<u8>, RunnerError> {
        let mut line = serde_json::to_vec(request).map_err(failed)?;
        line.push(b'\n');

        // Declared before the child, so that the child is gone first.
        let sandbox = Sandbox::create().map_err(failed)?;
        let dir = &self.runtime.dir;
        let mut child = sandbox
            .command(&dir.join("env/bin/python"), dir, request.model)
            .map_err(failed)?
            .args(["-I", "-B", "-X", "utf8"])
            .arg(fs::canonicalize(dir.join("driver.py")).map_err(failed)?)
            .env("HF_HUB_OFFLINE", "1")
            .spawn()
            .map_err(failed)?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");

        let mut output = Vec::new();
        let mut limited = stdout.take(MAX_OUTPUT_BYTES + 1);
        let (sent, read, log) = tokio::join!(
            // A driver that dies early closes the pipe; its log says why.
            stdin.write_all(&line),
            limited.read_to_end(&mut output),
            tail(stderr),
        );
        read.map_err(failed)?;
        if output.len() as u64 > MAX_OUTPUT_BYTES {
            return Err(RunnerError("the runtime wrote too much output".to_string()));
        }
        let status = child.wait().await.map_err(failed)?;
        drop(stdin);
        if !status.success() {
            return Err(RunnerError(format!("the runtime {status}: {log}")));
        }
        sent.map_err(failed)?;
        Ok(output)
    }
}

impl Runner for MlxRunner {
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a, ShardOutput> {
        Box::pin(self.write(lease))
    }

    fn score<'a>(&'a self, lease: &'a Lease, output: &'a [u8]) -> Running<'a, ShardScores> {
        Box::pin(self.score(lease, output))
    }
}

fn failed(err: impl std::fmt::Display) -> RunnerError {
    RunnerError(err.to_string())
}

/// Shards of one job must not repeat each other's random choices.
fn shard_seed(seed: u32, first_item: u32) -> u64 {
    let payload = SigningPayload::new("hearth/seed/v1")
        .field(seed.to_be_bytes())
        .field(first_item.to_be_bytes());
    let digest = Sha256::digest(payload.as_bytes());
    u64::from_be_bytes(digest[..8].try_into().expect("a digest has 32 bytes"))
}

/// One object per line. Anything else means that the driver misbehaved.
fn parse_lines<T: DeserializeOwned>(stdout: &[u8]) -> Result<Vec<T>, RunnerError> {
    stdout
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice)
        .collect::<Result<_, _>>()
        .map_err(|err| RunnerError(format!("unexpected output from the runtime: {err}")))
}

/// Read a log to its end and return the last part, safe to print.
async fn tail(mut log: impl AsyncRead + Unpin) -> String {
    let mut kept = Vec::new();
    let mut buffer = [0; 4096];
    while let Ok(read @ 1..) = log.read(&mut buffer).await {
        kept.extend_from_slice(&buffer[..read]);
        let excess = kept.len().saturating_sub(LOG_TAIL_BYTES);
        kept.drain(..excess);
    }
    // File names and prompts may contain terminal escapes.
    String::from_utf8_lossy(&kept)
        .trim()
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"text":"a\nb","finish_reason":"stop"}"#;

    #[test]
    fn foreign_output_is_refused() {
        let parse = |stdout: &str| parse_lines::<Completion>(stdout.as_bytes());
        assert_eq!(parse(&format!("{LINE}\n{LINE}\n")).unwrap().len(), 2);
        for stdout in [
            format!("{LINE}\nwarning: something"),
            format!(
                r#"{LINE}{}{{"text":"x","finish_reason":"stop","item":0}}"#,
                '\n'
            ),
        ] {
            assert!(parse(&stdout).is_err(), "{stdout}");
        }
        // Python writes this for a number that a score cannot be.
        let infinite = r#"{"tokens":1,"hotter":Infinity,"colder":0.0}"#;
        assert!(parse_lines::<Likelihood>(infinite.as_bytes()).is_err());
    }

    #[tokio::test]
    async fn logs_are_cut_and_cannot_control_the_terminal() {
        let log = format!("{}\x1b[2Jlast words\n", "x".repeat(10_000));
        let tail = tail(log.as_bytes()).await;
        assert!(tail.ends_with(" [2Jlast words"), "{tail}");
        assert!(tail.len() <= LOG_TAIL_BYTES);
    }
}
