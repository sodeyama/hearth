//! The MLX runtime. The tests that need a GPU and an installed runtime run with
//!
//! ```text
//! HEARTH_WORKER_DATA=<data_dir> cargo test --test mlx_tests -- --ignored
//! ```

use std::path::{Path, PathBuf};

use chrono::{Duration, Utc};
use hearth_client::api::Lease;
use hearth_core::{PASS_RATE, load_manifest};
use hearth_daemon::{InputStore, MlxRunner, MlxRuntime, Runner, WorkerConfig};
use serde_json::Value;

fn example(name: &str) -> PathBuf {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    examples.join(name)
}

#[test]
fn the_examples_name_the_runtime_of_this_build() {
    let reference = MlxRuntime::reference();
    let worker = WorkerConfig::load(&example("worker-mlx.toml")).unwrap();
    assert_eq!(worker.runtimes[0].reference, reference);
    let job = load_manifest(example("gsm-hard-mlx.hearth.toml")).unwrap();
    assert_eq!(job.workload.runtimes, [reference]);
}

fn lease() -> Lease {
    let manifest = load_manifest(example("gsm-hard-mlx.hearth.toml")).unwrap();
    Lease {
        lease_id: "lease".to_string(),
        job_id: "job".to_string(),
        shard_index: 1,
        items_start: 4,
        items_end: 8,
        runtime: MlxRuntime::reference(),
        workload: manifest.workload,
        quoted_ncu: 1.0,
        expires_at: Utc::now() + Duration::hours(1),
    }
}

fn runner() -> MlxRunner {
    let data = std::env::var_os("HEARTH_WORKER_DATA").expect("set HEARTH_WORKER_DATA");
    let data = PathBuf::from(data);
    let runtime = MlxRuntime::new(&data);
    assert!(runtime.is_installed(), "run `hearthd runtime install`");
    MlxRunner::new(runtime, InputStore::new(data).unwrap(), 4 << 30)
}

#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn a_model_answers_the_same_way_twice() {
    let runner = runner();
    let mut lease = lease();
    let params = &mut lease.workload.params;
    params.insert("temperature".to_string(), 0.8.into());
    params.insert("rollouts_per_prompt".to_string(), 2.into());
    params.insert("max_tokens".to_string(), 24.into());

    let first = runner.run(&lease).await.unwrap();
    let records: Vec<Value> = first
        .bytes
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    let passes = records.iter().filter(|record| record["passed"] == true);
    let rate = passes.count() as f64 / records.len() as f64;
    assert_eq!(first.metrics[PASS_RATE], rate);
    assert!(records.iter().all(|record| record["passed"].is_boolean()));
    let slots: Vec<_> = records
        .iter()
        .map(|record| (record["item"].as_u64(), record["rollout"].as_u64()))
        .collect();
    let expected = (4..8).flat_map(|item| [(Some(item), Some(0)), (Some(item), Some(1))]);
    assert!(slots.into_iter().eq(expected));
    assert_eq!(records[0]["finish_reason"], "length");
    assert!(records[0]["text"].as_str().unwrap().len() > 24);
    assert_ne!(records[0]["text"], records[1]["text"]);

    let second = runner.run(&lease).await.unwrap();
    assert_eq!(first, second);

    lease.workload.params.insert("seed".to_string(), 1.into());
    let reseeded = runner.run(&lease).await.unwrap();
    assert_ne!(first, reseeded);
}

#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn unusable_shards_say_why() {
    let runner = runner();
    let mut wrong_field = lease();
    let params = &mut wrong_field.workload.params;
    params.insert("prompt_field".to_string(), "question".into());
    let err = runner.run(&wrong_field).await.unwrap_err();
    assert!(err.to_string().contains("no text in 'question'"), "{err}");

    let mut unanswered = lease();
    let verifier = unanswered.workload.verifier.as_mut().unwrap();
    verifier.answer_field = "code".to_string();
    let err = runner.run(&unanswered).await.unwrap_err();
    assert!(err.to_string().contains("no readable answer"), "{err}");
}
