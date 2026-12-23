//! Generates text with `mlx-lm` on Apple Silicon (RFC-0003 §5).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use hearth_client::api::Lease;
use hearth_core::{GenerationParams, SigningPayload, WorkloadPrimitive};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::inputs::InputStore;
use crate::runner::{Runner, RunnerError, Running, ShardOutput};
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
}

/// One line of the driver's stdout.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    text: String,
    finish_reason: FinishReason,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FinishReason {
    Stop,
    Length,
}

/// One line of the shard output.
#[derive(Serialize)]
struct Record<'a> {
    item: u32,
    rollout: u32,
    text: &'a str,
    finish_reason: FinishReason,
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

    async fn generate(&self, lease: &Lease) -> Result<ShardOutput, RunnerError> {
        let workload = &lease.workload;
        if workload.primitive == WorkloadPrimitive::TrainLocalStep {
            return Err(RunnerError("mlx-lm does not train".to_string()));
        }
        if let Some(verifier) = &workload.verifier {
            let message = format!("verifier '{verifier}' is not implemented");
            return Err(RunnerError(message));
        }
        let params = GenerationParams::from_workload(workload).map_err(RunnerError)?;
        let items = lease.items_start..lease.items_end;
        let prompts = self
            .inputs
            .dataset_items(workload, items.clone())
            .await
            .map_err(failed)?
            .iter()
            .map(|item| Some(item.get(&params.prompt_field)?.as_str()?.to_string()))
            .collect::<Option<Vec<String>>>()
            .ok_or_else(|| {
                let field = &params.prompt_field;
                RunnerError(format!("a dataset item has no text in '{field}'"))
            })?;
        let model = self
            .inputs
            .model(
                &workload.model_uri,
                &workload.model_revision,
                self.max_model_bytes,
            )
            .await
            .map_err(failed)?;
        let model = fs::canonicalize(model).map_err(failed)?;
        let stdout = self
            .execute(&Request {
                model: &model,
                prompts: &prompts,
                rollouts_per_prompt: params.rollouts_per_prompt,
                max_tokens: params.max_tokens,
                temperature: params.temperature,
                seed: shard_seed(params.seed, lease.items_start),
            })
            .await?;
        Ok(ShardOutput {
            bytes: encode_output(&stdout, items, params.rollouts_per_prompt)?,
            metrics: BTreeMap::new(),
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
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a> {
        Box::pin(self.generate(lease))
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

/// Check that every completion is there and write the shard output.
fn encode_output(
    stdout: &[u8],
    items: std::ops::Range<u32>,
    rollouts: u32,
) -> Result<Vec<u8>, RunnerError> {
    let completions = stdout
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice)
        .collect::<Result<Vec<Completion>, _>>()
        .map_err(|err| RunnerError(format!("unexpected output from the runtime: {err}")))?;
    let expected = items.len() * rollouts as usize;
    if completions.len() != expected {
        let actual = completions.len();
        return Err(RunnerError(format!(
            "the runtime returned {actual} completions instead of {expected}"
        )));
    }
    let slots = items.flat_map(|item| (0..rollouts).map(move |rollout| (item, rollout)));
    let mut output = Vec::new();
    for ((item, rollout), completion) in slots.zip(&completions) {
        let record = Record {
            item,
            rollout,
            text: &completion.text,
            finish_reason: completion.finish_reason,
        };
        serde_json::to_writer(&mut output, &record).map_err(failed)?;
        output.push(b'\n');
    }
    Ok(output)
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
    fn completions_are_numbered_by_the_worker() {
        let stdout = [LINE; 4].join("\n");
        let output = encode_output(stdout.as_bytes(), 7..9, 2).unwrap();
        let output = String::from_utf8(output).unwrap();
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[1],
            r#"{"item":7,"rollout":1,"text":"a\nb","finish_reason":"stop"}"#
        );
        assert!(lines[2].starts_with(r#"{"item":8,"rollout":0,"#));
    }

    #[test]
    fn incomplete_or_foreign_output_is_refused() {
        for stdout in [
            String::new(),
            LINE.to_string(),
            [LINE; 3].join("\n"),
            format!("{LINE}\nwarning: something"),
            format!(
                r#"{LINE}{}{{"text":"x","finish_reason":"stop","item":0}}"#,
                '\n'
            ),
        ] {
            assert!(
                encode_output(stdout.as_bytes(), 0..2, 1).is_err(),
                "{stdout}"
            );
        }
    }

    #[tokio::test]
    async fn logs_are_cut_and_cannot_control_the_terminal() {
        let log = format!("{}\x1b[2Jlast words\n", "x".repeat(10_000));
        let tail = tail(log.as_bytes()).await;
        assert!(tail.ends_with(" [2Jlast words"), "{tail}");
        assert!(tail.len() <= LOG_TAIL_BYTES);
    }
}
