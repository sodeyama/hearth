#![cfg(any(target_os = "macos", target_os = "linux"))]

use super::*;
use super::{
    crew::Crew,
    cross::{Recorded, replay},
};
#[cfg(target_os = "macos")]
use crate::MlxRuntime as Fixed;
#[cfg(target_os = "linux")]
use crate::VllmRuntime as Fixed;
use crate::{InputStore, Runner, TextRunner};
use hearth_client::{
    api::{Lease, MAX_OUTPUT_BYTES},
    auth::sha256_hex,
    invitation::Transcript,
    managed::ScopedJob,
};
use hearth_core::scores_agree;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::timeout;

const MODEL: &str = "hf://Qwen/Qwen2.5-0.5B-Instruct";
const VERSION: &str = "7ae557604adf67be50417f59c2c2f167def9a775";

fn fixture(root: &Path, manifest: String) -> String {
    let mut data = String::new();
    for n in 10..22 {
        let row = serde_json::json!({"question":format!("Add {n} and 30. Give a short answer.")});
        writeln!(data, "{row}").unwrap();
    }
    let digest = sha256_hex(data.as_bytes());
    let dir = root.join("datasets");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{digest}.jsonl")), data).unwrap();
    manifest.replace("hf://alice/model",MODEL)
        .replace(&"10".repeat(20),VERSION)
        .replace(&"0f".repeat(32),&digest)
        .replace("dataset_items = 16","dataset_items = 12")
        .replace("shard_size = 4","shard_size = 3")
        .replace("[scheduling]","[workload.params]\nprompt_field='question'\nrollouts_per_prompt=4\ntemperature=0.7\nmax_tokens=16\n[scheduling]")
}

fn local(root: &Path) -> TextRunner<Fixed> {
    let cache = PathBuf::from(std::env::var_os("HEARTH_WORKER_DATA").unwrap());
    #[cfg(target_os = "macos")]
    let (runtime, memory_gib) = (Fixed::new(&cache), 4u64);
    #[cfg(target_os = "linux")]
    let (runtime, memory_gib) = (Fixed::new(&cache, 12), 12u64);
    assert!(runtime.is_installed());
    let models = cache.join("models").canonicalize().unwrap();
    assert!(
        models
            .join("Qwen--Qwen2.5-0.5B-Instruct")
            .join(VERSION)
            .is_dir()
    );
    std::os::unix::fs::symlink(models, root.join("models")).unwrap();
    TextRunner::new(
        runtime,
        InputStore::new(root.to_owned()).unwrap(),
        memory_gib << 30,
    )
}

async fn record(runner: &impl Runner, job: &ScopedJob, shard: u32) -> Recorded {
    let d = job.draft();
    let w = &d.workload;
    assert_eq!(
        (d.shard_size, d.rollouts_per_prompt, w.dataset_items),
        (3, 4, 12)
    );
    assert_eq!(w.model_uri, MODEL);
    assert_eq!(w.model_revision, VERSION);
    assert_eq!(w.runtimes, [Fixed::reference()]);
    assert!(shard < 4);
    let mut lease = Lease {
        lease_id: id(210 + shard as u8),
        job_id: job.id().into(),
        shard_index: shard,
        items_start: 3 * shard,
        items_end: 3 * (shard + 1),
        workload: w.clone(),
        runtime: Fixed::reference(),
        output_to_score: None,
        completions_to_score: vec![],
        max_output_bytes: MAX_OUTPUT_BYTES,
        quoted_ncu: d.ncu_per_shard,
        expires_at: Utc::now() + chrono::Duration::minutes(4),
    };
    let limit = Duration::from_secs(75);
    let out = timeout(limit, runner.run(&lease)).await.unwrap().unwrap();
    assert_eq!(out.bytes.iter().filter(|&&b| b == b'\n').count(), 12);
    lease.output_to_score = Some(sha256_hex(&out.bytes));
    lease.completions_to_score = (0..12).collect();
    let mut readings = Vec::new();
    for n in 0..2 {
        lease.lease_id = id(220 + 2 * shard as u8 + n);
        let value = timeout(limit, runner.score(&lease, &out.bytes))
            .await
            .unwrap()
            .unwrap();
        assert!(value.metrics.is_empty());
        assert_eq!(value.scores.len(), 12);
        readings.push(value.scores);
    }
    let scores: [_; 2] = readings.try_into().unwrap();
    assert!(scores_agree(&scores[0], &scores[1]));
    Recorded { out, scores }
}

async fn capture_before_replay(a: &Crew, b: &Crew, doc: &Transcript, writers: &[u8]) {
    let root = &a.lab.broker.config.data_dir;
    let file = a.register_with(b, writers, |s| fixture(root, s));
    let job = file.verify(&a.lab.owner, file.stage.body.issued).unwrap();
    let runner = local(root);
    let mut inputs = Vec::new();
    for shard in 0..4 {
        inputs.push(record(&runner, &job, shard).await);
        eprintln!(
            "{} captured shard {shard} with two score passes",
            a.lab.owner.guild.domain
        );
    }
    for db in [&a.lab.broker, &b.lab.broker] {
        db.transact(|d| {
            let active: u32 = d.query_row(
                "SELECT COUNT(*) FROM scoped_bids WHERE returned_ms IS NULL",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(active, 0);
            Ok(())
        })
        .unwrap();
    }
    println!(
        "local fixture home={} shards=4 generations=48 score_passes=2 remote_workers=0",
        a.lab.owner.guild.domain
    );
    replay(a, b, doc, writers, &file, Some(inputs));
}

pub(super) async fn both_directions() {
    let a = Crew::with_runtime(false, Fixed::reference());
    let b = Crew::with_runtime(true, Fixed::reference());
    a.team();
    b.team();
    let doc = a.partner(&b);
    capture_before_replay(&a, &b, &doc, &[b.writer]).await;
    capture_before_replay(&b, &a, &doc, &[a.writer, a.writer + 1]).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "local vLLM fixture only, requires matching CLI binaries and a prepared offline model cache"]
async fn local_vllm_recordings_replay_across_two_disposable_guilds() {
    both_directions().await;
}
