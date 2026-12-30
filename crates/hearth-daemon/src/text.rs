//! Runs shards that generate text, with any runtime that has a driver
//! (RFC-0003 §2).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use hearth_client::api::Lease;
use hearth_core::sample::{most_tokens, score_batches};
use hearth_core::{
    Completion, GenerationParams, Likelihood, Score, ShardEncoder, ShardOutput, SigningPayload,
    WorkloadPrimitive, scores, scoring_temperature,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;

use crate::inputs::InputStore;
use crate::runner::{Runner, RunnerError, Running, ShardScores};
pub(crate) mod attached;
#[cfg(target_os = "macos")]
pub(crate) mod supervised;

#[cfg(test)]
fn calibration_lease(runtime: String) -> Lease {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/gsm-hard-small.hearth.toml");
    let mut workload = hearth_core::load_manifest(path).unwrap().workload;
    workload.dataset_sha256 =
        "30102584560001a8e140d3e68ca2f96ceda11e6156b5298b8a349c5e2e0ff9c5".into();
    workload.dataset_items = 12;
    workload.params.insert("max_tokens".into(), 100.into());
    Lease {
        lease_id: "calibration".into(),
        job_id: "local".into(),
        shard_index: 0,
        items_start: 0,
        items_end: 1,
        runtime,
        workload,
        output_to_score: None,
        completions_to_score: vec![],
        max_output_bytes: hearth_client::api::MAX_OUTPUT_BYTES,
        quoted_ncu: 1.0,
        expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
    }
}

/// Turns text into tokens and back, the same way for every runtime.
pub(crate) const DRIVER: &str = include_str!("../runtimes/driver.py");

/// Most output accepted from one shard.
const MAX_OUTPUT_BYTES: u64 = 64 << 20;
/// More than what the driver writes about one token when it scores a text.
const MAX_BYTES_PER_TOKEN: u64 = 64;
/// How much of the runtime's log to keep for error messages.
const LOG_TAIL_BYTES: usize = 2_000;

/// A runtime whose driver reads a request from stdin and answers on stdout.
pub trait TextRuntime: Send + Sync {
    /// Start the driver, cut off from everything but itself, the GPU, and `model`.
    fn start(&self, model: &Path) -> io::Result<Driver>;
}

/// A running driver. Dropping it stops the driver.
pub struct Driver {
    /// All three of its streams are pipes.
    pub(crate) child: Child,
    /// Where the driver finds the model.
    pub(crate) model: PathBuf,
    /// Dropped last, because it cleans up after the child.
    pub(crate) _confinement: Box<dyn Send>,
}

/// Runs shards with an installed [`TextRuntime`].
#[derive(Debug)]
pub struct TextRunner<R> {
    runtime: R,
    inputs: InputStore,
    memory_bytes: u64,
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
    /// How much of the GPU's memory the driver may use.
    memory_bytes: u64,
    /// Texts to score. Without them, the driver writes some.
    #[serde(skip_serializing_if = "Option::is_none")]
    completions: Option<&'a [Completion]>,
    /// Where these texts are among the completions of the shard.
    #[serde(skip_serializing_if = "Option::is_none")]
    places: Option<&'a [u32]>,
}

/// Everything that the driver and the encoder need to know about a shard.
struct Shard {
    params: GenerationParams,
    prompts: Vec<String>,
    /// Empty if the job has no verifier.
    answers: Vec<f64>,
    model: PathBuf,
    memory_bytes: u64,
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

    /// Have the driver write the shard's texts, or score those given, which are the ones
    /// that the lease names.
    fn request<'a>(
        &'a self,
        lease: &'a Lease,
        completions: Option<&'a [Completion]>,
    ) -> Request<'a> {
        let params = &self.params;
        let temperature = match completions {
            Some(_) => scoring_temperature(params),
            None => params.temperature,
        };
        Request {
            model: &self.model,
            prompts: &self.prompts,
            rollouts_per_prompt: params.rollouts_per_prompt,
            max_tokens: params.max_tokens,
            temperature,
            seed: shard_seed(&lease.job_id, params.seed, lease.items_start),
            memory_bytes: self.memory_bytes,
            completions,
            places: completions.map(|_| lease.completions_to_score.as_slice()),
        }
    }
}

impl Request<'_> {
    /// Most output that the driver has a reason to write. A limit that is too low for
    /// the longest texts would keep everybody from scoring them.
    fn max_output_bytes(&self) -> u64 {
        self.completions.map_or(MAX_OUTPUT_BYTES, |completions| {
            // The end of a text counts like a token, and so do the other fields twice.
            let tokens = u64::from(self.max_tokens) + 4;
            completions.len() as u64 * tokens * MAX_BYTES_PER_TOKEN
        })
    }
}

impl<R: TextRuntime> TextRunner<R> {
    /// Serve shards whose model fits into `memory_bytes`.
    #[must_use]
    pub fn new(runtime: R, inputs: InputStore, memory_bytes: u64) -> Self {
        Self {
            runtime,
            inputs,
            memory_bytes,
        }
    }

    /// Check a lease and fetch what it names.
    async fn prepare(&self, lease: &Lease) -> Result<Shard, RunnerError> {
        let workload = &lease.workload;
        if workload.primitive == WorkloadPrimitive::TrainLocalStep {
            return Err(RunnerError("this runtime does not train".to_string()));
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
                self.memory_bytes,
            )
            .await
            .map_err(failed)?;
        Ok(Shard {
            model: fs::canonicalize(model).map_err(failed)?,
            params,
            prompts,
            answers,
            memory_bytes: self.memory_bytes,
        })
    }

    async fn write(&self, lease: &Lease) -> Result<ShardOutput, RunnerError> {
        let shard = self.prepare(lease).await?;
        let stdout = self.execute(shard.request(lease, None)).await?;
        let completions: Vec<Completion> = parse_lines(&stdout)?;
        shard.encoder(lease).encode(&completions).map_err(failed)
    }

    async fn score(&self, lease: &Lease, output: &[u8]) -> Result<ShardScores, RunnerError> {
        let shard = self.prepare(lease).await?;
        let (completions, metrics) = shard.encoder(lease).check(output).map_err(failed)?;
        let completions = pick(completions, &lease.completions_to_score)?;
        let scores = self.score_batch(&shard, lease, &completions).await?;
        Ok(ShardScores { metrics, scores })
    }

    async fn score_batch(
        &self,
        shard: &Shard,
        lease: &Lease,
        completions: &[Completion],
    ) -> Result<Vec<Score>, RunnerError> {
        let request = shard.request(lease, Some(completions));
        let found: Vec<Option<Likelihood>> = parse_lines(&self.execute(request).await?)?;
        if found.len() != completions.len() {
            return Err(RunnerError("the runtime skipped completions".to_string()));
        }
        Ok(scores(&found, &shard.params))
    }

    /// Send the driver a request and return what it wrote to stdout.
    async fn execute(&self, mut request: Request<'_>) -> Result<Vec<u8>, RunnerError> {
        let mut driver = self.runtime.start(request.model).map_err(failed)?;
        request.model = &driver.model;
        let mut line = serde_json::to_vec(&request).map_err(failed)?;
        line.push(b'\n');

        let child = &mut driver.child;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");

        let mut output = Vec::new();
        let max_output_bytes = request.max_output_bytes();
        let mut limited = stdout.take(max_output_bytes + 1);
        let (sent, read, log) = tokio::join!(
            // A driver that dies early closes the pipe; its log says why.
            stdin.write_all(&line),
            limited.read_to_end(&mut output),
            tail(stderr),
        );
        read.map_err(failed)?;
        if output.len() as u64 > max_output_bytes {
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

impl<R: TextRuntime> Runner for TextRunner<R> {
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a, ShardOutput> {
        Box::pin(self.write(lease))
    }

    fn score<'a>(&'a self, lease: &'a Lease, output: &'a [u8]) -> Running<'a, ShardScores> {
        Box::pin(self.score(lease, output))
    }

    fn score_all<'a>(
        &'a self,
        mut lease: Lease,
        output: &'a [u8],
        tokens: &'a [u32],
    ) -> Running<'a, ShardScores> {
        Box::pin(async move {
            let shard = self.prepare(&lease).await?;
            let (texts, metrics) = shard.encoder(&lease).check(output).map_err(failed)?;
            let bounds = texts
                .iter()
                .map(|t| most_tokens(t, shard.params.max_tokens));
            if texts.is_empty() || !bounds.eq(tokens.iter().copied()) {
                return Err(RunnerError(
                    "the token bounds do not match the output".into(),
                ));
            }
            let mut scores = Vec::with_capacity(texts.len());
            for range in score_batches(tokens) {
                lease.completions_to_score = range.clone().map(|n| n as u32).collect();
                scores.extend(self.score_batch(&shard, &lease, &texts[range]).await?);
            }
            Ok(ShardScores { metrics, scores })
        })
    }
}

fn failed(err: impl std::fmt::Display) -> RunnerError {
    RunnerError(err.to_string())
}

/// The completions at these places, which have to be in ascending order.
fn pick(completions: Vec<Completion>, places: &[u32]) -> Result<Vec<Completion>, RunnerError> {
    let mut wanted = places.iter().map(|&place| place as usize).peekable();
    let picked: Vec<_> = completions
        .into_iter()
        .enumerate()
        .filter_map(|(place, completion)| wanted.next_if_eq(&place).map(|_| completion))
        .collect();
    if picked.is_empty() || wanted.peek().is_some() {
        let message = "the lease does not name completions of the shard in order";
        return Err(RunnerError(message.to_string()));
    }
    Ok(picked)
}

/// Start of the random numbers that choose the tokens of a shard. No other shard has the
/// same ones, not even in a job that asks for the same again. Otherwise the text of one
/// would do for the other.
fn shard_seed(job_id: &str, seed: u32, first_item: u32) -> u64 {
    let payload = SigningPayload::new("hearth/seed/v2")
        .field(job_id)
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
        let named = LINE.replace("\"a\\nb\"", "\"a\\nb\", \"tokens\": [64, 1699]");
        let found = parse(&format!("{LINE}\n{named}\n")).unwrap();
        assert_eq!(found[0].tokens, None);
        assert_eq!(found[1].tokens, Some(vec![64, 1699]));
        for stdout in [
            format!("{LINE}\nwarning: something"),
            format!(
                r#"{LINE}{}{{"text":"x","finish_reason":"stop","item":0}}"#,
                '\n'
            ),
        ] {
            assert!(parse(&stdout).is_err(), "{stdout}");
        }
    }

    #[test]
    fn the_runtime_says_how_likely_a_text_is() {
        let parse = |stdout: &str| parse_lines::<Option<Likelihood>>(stdout.as_bytes());
        let line =
            r#"{"chosen":[[0.5,0,1.0,1e-30],[1.0,0.75,0.25,0.0]],"hotter":0.25,"colder":-1.5}"#;
        let found = parse(&format!("{line}\nnull\n")).unwrap();
        let chosen = &found[0].as_ref().unwrap().chosen;
        assert_eq!(*chosen, [[0.5, 0.0, 1.0, 1e-30], [1.0, 0.75, 0.25, 0.0]]);
        assert_eq!(found[1], None);
        // Python writes this for a number that a score cannot be.
        assert!(parse(&line.replace("0.25", "Infinity")).is_err());
        assert!(parse(&line.replace("0.75", "NaN")).is_err());
    }

    #[test]
    fn a_scorer_only_looks_at_completions_that_the_lease_names() {
        let completion = |text: u32| Completion {
            text: text.to_string(),
            tokens: None,
            finish_reason: hearth_core::FinishReason::Stop,
        };
        let shard = || (0..4).map(completion).collect::<Vec<_>>();
        let texts = |places: &[u32]| -> Option<Vec<String>> {
            let picked = pick(shard(), places).ok()?;
            Some(picked.into_iter().map(|one| one.text).collect())
        };
        assert_eq!(texts(&[0, 1, 2, 3]).unwrap(), ["0", "1", "2", "3"]);
        assert_eq!(texts(&[1, 3]).unwrap(), ["1", "3"]);
        // The random numbers of a text depend on its place, so a mix-up refutes it.
        for wrong in [&[][..], &[4], &[1, 4], &[3, 1], &[1, 1]] {
            assert_eq!(texts(wrong), None, "{wrong:?}");
        }
    }

    #[tokio::test]
    async fn a_review_reads_the_dataset_once_and_keeps_the_original_places() {
        use std::process::Stdio;

        struct Echo(PathBuf);

        impl TextRuntime for Echo {
            fn start(&self, model: &Path) -> io::Result<Driver> {
                let first = fs::metadata(&self.0)?.len() > 0;
                fs::write(&self.0, [])?;
                let child = tokio::process::Command::new("python3")
                    .args([
                        "-I",
                        "-B",
                        "-c",
                        r#"
import json, sys
req = json.loads(input())
assert req["prompts"] == ["sum"]
assert req["places"] == list(range(int(sys.argv[1]), int(sys.argv[2])))
for i, text in zip(req["places"], req["completions"]):
    assert int(text["text"]) == i
    print(json.dumps(dict(hotter=i, colder=i, chosen=[])))
"#,
                    ])
                    .args(if first { ["0", "128"] } else { ["128", "132"] })
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()?;
                Ok(Driver {
                    child,
                    model: model.into(),
                    _confinement: Box::new(()),
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut job = hearth_core::parse_manifest_toml(include_str!(
            "../../../examples/gsm-hard-small.hearth.toml"
        ))
        .unwrap();
        let workload = &mut job.workload;
        workload.verifier = None;
        workload.dataset_items = 1;
        workload
            .params
            .insert("rollouts_per_prompt".into(), 132.into());
        let row = br#"{"input":"sum"}"#;
        workload.dataset_sha256 = hearth_client::auth::sha256_hex(row);
        fs::create_dir(root.join("datasets")).unwrap();
        let file = root
            .join("datasets")
            .join(format!("{}.jsonl", workload.dataset_sha256));
        fs::write(&file, row).unwrap();
        let model = workload
            .model_uri
            .strip_prefix("hf://")
            .unwrap()
            .replace('/', "--");
        fs::create_dir_all(
            root.join("models")
                .join(model)
                .join(&workload.model_revision),
        )
        .unwrap();
        let inputs = InputStore::new(root.into()).unwrap();
        let runner = TextRunner::new(Echo(file), inputs, 1 << 30);
        let lease = Lease {
            lease_id: "review".into(),
            job_id: "job".into(),
            shard_index: 0,
            items_start: 0,
            items_end: 1,
            runtime: workload.runtimes[0].clone(),
            workload: job.workload,
            output_to_score: None,
            completions_to_score: vec![],
            max_output_bytes: hearth_client::api::MAX_OUTPUT_BYTES,
            quoted_ncu: 1.0,
            expires_at: chrono::Utc::now(),
        };
        let texts: Vec<_> = (0..132)
            .map(|i| Completion {
                text: format!("{i:03}"),
                tokens: None,
                finish_reason: hearth_core::FinishReason::Stop,
            })
            .collect();
        let output = ShardEncoder {
            items: 0..1,
            rollouts_per_prompt: 132,
            verifier: None,
        }
        .encode(&texts)
        .unwrap();
        assert!(
            runner
                .score_all(lease.clone(), &output.bytes, &[3; 128])
                .await
                .is_err()
        );
        let got = runner
            .score_all(lease, &output.bytes, &[3; 132])
            .await
            .unwrap();
        assert_eq!(got.scores.len(), 132);
        for (n, score) in got.scores.iter().enumerate() {
            assert_eq!(score.temperature, n as f64);
        }
    }

    /// Whoever hands in the longest texts must not get away without an audit.
    #[test]
    fn the_longest_texts_leave_room_for_their_scores() {
        let completion = Completion {
            text: String::new(),
            tokens: None,
            finish_reason: hearth_core::FinishReason::Stop,
        };
        let completions = vec![completion; 3];
        let request = |completions| Request {
            model: Path::new("model"),
            prompts: &[],
            rollouts_per_prompt: 1,
            max_tokens: 32_768,
            temperature: 0.2,
            seed: 0,
            memory_bytes: 0,
            completions,
            places: None,
        };
        let longest = "[1.2345678e-07,1.2345678e-10,1.2345678e-10,1.2345678e-10],".repeat(32_769);
        let number = "-12345.678901234567";
        let line = format!(
            r#"{{"chosen":[{longest}],"hotter":{number},"colder":{number}}}{}"#,
            '\n'
        );
        let limit = request(Some(&completions)).max_output_bytes();
        assert!(line.len() as u64 * 3 <= limit);
        assert_eq!(request(None).max_output_bytes(), MAX_OUTPUT_BYTES);
    }

    /// The text of one shard would otherwise do for another.
    #[test]
    fn no_other_shard_has_the_same_random_numbers() {
        let seed = shard_seed("job", 0, 4);
        assert_eq!(shard_seed("job", 0, 4), seed);
        assert_ne!(shard_seed("job", 0, 8), seed);
        assert_ne!(shard_seed("job", 1, 4), seed);
        assert_ne!(shard_seed("same job again", 0, 4), seed);
    }

    #[tokio::test]
    async fn logs_are_cut_and_cannot_control_the_terminal() {
        let log = format!("{}\x1b[2Jlast words\n", "x".repeat(10_000));
        let tail = tail(log.as_bytes()).await;
        assert!(tail.ends_with(" [2Jlast words"), "{tail}");
        assert!(tail.len() <= LOG_TAIL_BYTES);
    }
}
