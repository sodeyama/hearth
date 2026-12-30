use super::*;
use hearth_client::{api::Lease, managed::Award};
use hearth_daemon::InputStore;
use std::fs;

#[cfg(target_os = "macos")]
mod arm;
mod fixed;
mod journal;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod pair;

const MODEL: &str = "hf://Qwen/Qwen2.5-0.5B-Instruct";
const VERSION: &str = "7ae557604adf67be50417f59c2c2f167def9a775";

fn dataset(home: &Path) -> String {
    let mut data = String::new();
    for item in 0..4 {
        let question = format!(
            "Add {} and 30. End the answer with #### followed by the number.",
            item + 12
        );
        let row = serde_json::json!({"question":question,"target":item+42});
        data.push_str(&row.to_string());
        data.push('\n');
    }
    let hash = hearth_client::auth::sha256_hex(data.as_bytes());
    let cache = home.join("datasets");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join(format!("{hash}.jsonl")), data).unwrap();
    hash
}

fn fixture(original: String, home: &Path) -> String {
    let hash = dataset(home);
    original
        .replace("hf://alice/model", MODEL)
        .replace(&"10".repeat(20), VERSION)
        .replace(&"0f".repeat(32), &hash)
        .replace("dataset_items = 16", "dataset_items = 4")
        .replace("shard_size = 4", "shard_size = 1")
        .replace(
            "[scheduling]",
            r#"verifier = { name = "hearth.verifiers.numeric_answer_v1", answer_field = "target" }

[workload.params]
prompt_field = "question"
rollouts_per_prompt = 1
temperature = 0.2
max_tokens = 64

[scheduling]"#,
        )
}

fn lease(job: &ApprovedJob, a: &Award) -> Result<Lease> {
    let g = &a.grant.body;
    let task = &a.task;
    if !job.covers(task)
        || task.role != Role::Generate
        || task.runtime != MlxRuntime::reference()
        || task.digest().as_ref() != Some(&g.task)
        || g.shard != task.shard
        || job.workload().model_uri != MODEL
        || job.workload().model_revision != VERSION
    {
        return Err(Fault::InvalidResponse);
    }
    Ok(Lease {
        lease_id: g.lease.clone(),
        job_id: job.id().into(),
        shard_index: task.shard,
        items_start: task.start,
        items_end: task.end,
        runtime: task.runtime.clone(),
        workload: job.workload().clone(),
        output_to_score: None,
        completions_to_score: vec![],
        max_output_bytes: task.max_output_bytes as usize,
        quoted_ncu: task.quote,
        expires_at: chrono::DateTime::from_timestamp_millis(g.expires)
            .ok_or(Fault::InvalidResponse)?,
    })
}

#[tokio::test]
async fn a_local_driver_input_covers_only_the_exact_signed_trial_shard() {
    let mut lab = Pilot::with_manifest(1, false, fixture).await;
    let node = &mut lab.nodes[0];
    let (_, _, request, d) = node.poll(&lab.home, &lab.plan, 1);
    let job = d.verify_own(&lab.plan, &node.consent, &request).unwrap();
    assert_eq!(job.shards(), 4);
    let a = d.award.unwrap();
    let local = lease(&job, &a).unwrap();
    assert_eq!((local.items_start, local.items_end), (0, 1));
    assert_eq!(local.lease_id, a.grant.body.lease);
    let store = InputStore::new(lab.home.config().data_dir.clone()).unwrap();
    let answers = store
        .dataset_items(&local.workload, 0..4, |v| {
            v["target"].as_i64().ok_or_else(|| "no label".into())
        })
        .await
        .unwrap();
    assert_eq!(answers, [42, 43, 44, 45]);
    for op in 0..6 {
        let mut bad = a.clone();
        match op {
            0 => bad.task.end += 1,
            1 => bad.task.runtime = "other".into(),
            2 => bad.grant.body.shard += 1,
            3 => bad.task.max_output_bytes -= 1,
            4 => bad.task.quote += 1.0,
            _ => bad.task.role = Role::Score,
        }
        assert!(lease(&job, &bad).is_err());
    }
}
