use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

mod tools;

fn exchange<'a>(
    root: &Path,
    args: &[&str],
    input: impl IntoIterator<Item = &'a Value>,
) -> Vec<Value> {
    let mut child = Command::new(env::var_os("HEARTH_TEST_CLI").unwrap())
        .env_clear()
        .env("HEARTH_HOME", root)
        .current_dir(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    for value in input {
        writeln!(pipe, "{value}").unwrap();
    }
    drop(pipe);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr)
    );

    std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn cli(root: &Path, args: &[&str], input: Option<&Value>) -> Value {
    let [result]: [Value; 1] = exchange(root, args, input).try_into().unwrap();
    assert_eq!(result["ok"], true);
    result
}

pub(super) fn seal(root: &Path, template: &str, inventory: &str, ids: &[String]) -> Proposal {
    assert_eq!(ids.len(), 2);
    fs::write(root.join("draft.toml"), template).unwrap();
    fs::write(root.join("inventory"), inventory).unwrap();
    let owner = cli(
        root,
        &[
            "managed",
            "handoff-draft",
            "draft.toml",
            "--profile",
            "desk",
            "--inventory",
            "inventory",
            "--device",
            &ids[0],
            "--device",
            &ids[1],
            "--inbox",
            "inbox",
            "--out",
            "summary",
            "--json",
        ],
        None,
    );
    let id = owner["draft_id"].as_str().unwrap();
    let inbox = root.join("inbox/managed-v1");
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 1);
    let draft = inbox.join(format!("managed-{id}.json"));
    let sealed = fs::read(&draft).unwrap();
    let reader = tempdir().unwrap();
    let report = fs::read_to_string(root.join("summary")).unwrap();
    for secret in [
        &ids[0][..],
        &ids[1][..],
        "github:alice",
        "desk",
        "home.example",
        "http://",
        "Qwen",
    ] {
        assert!(!report.contains(secret));
    }
    fs::write(reader.path().join("summary"), report).unwrap();
    let query = |request: Value| {
        cli(
            reader.path(),
            &["agent", "--summary", "summary", "--json"],
            Some(&request),
        )
    };
    let capabilities = query(json!({"op":"hearth_capabilities"}));
    let request = json!({"op":"hearth_prepare","template":capabilities["template"]});
    let snapshot = query(request.clone());
    assert_eq!(snapshot["draft_id"], id);
    assert_eq!(snapshot["shards"], 4);
    assert_eq!(snapshot["generation_rollouts"], 48);
    assert_eq!(
        snapshot["estimated_ncu"],
        owner["preview"]["quote"]["estimated_ncu"]
    );
    for name in ["reserved", "managed_submission", "submitted"] {
        assert_eq!(snapshot[name], false);
    }
    tools::compare(reader.path(), "summary", &capabilities, &request, &snapshot);
    assert_eq!(query(request), snapshot);
    assert_eq!(
        query(json!({"op":"hearth_get_draft","draft_id":id})),
        snapshot
    );
    assert_eq!(fs::read(&draft).unwrap(), sealed);
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 1);
    serde_json::from_slice(&sealed).unwrap()
}

pub(super) fn progress(root: &Path, job: &str, stage: &str, held: u32) {
    cli(
        root,
        &[
            "managed",
            "handoff",
            job,
            "--profile",
            "desk",
            "--out",
            stage,
            "--detail",
            "--json",
        ],
        None,
    );
    let raw = fs::read_to_string(root.join(stage)).unwrap();
    for private in [
        job,
        &"01".repeat(16),
        &"02".repeat(16),
        "home.example",
        "github:",
        "desk",
        "model",
        "output",
        "http://",
    ] {
        assert!(!raw.contains(private));
    }
    let reader = tempdir().unwrap();
    fs::write(reader.path().join("view"), raw).unwrap();
    let data = cli(
        reader.path(),
        &["agent", "--summary", "view", "--json"],
        Some(&json!({"op":"hearth_list_jobs"})),
    );
    assert_eq!(data["mode"], "managed_progress");
    let cap = cli(
        reader.path(),
        &["agent", "--summary", "view", "--json"],
        Some(&json!({"op":"hearth_capabilities"})),
    );
    tools::compare(
        reader.path(),
        "view",
        &cap,
        &json!({"op":"hearth_list_jobs"}),
        &data,
    );
    assert_eq!(data["live"], false);
    assert_eq!(data["jobs"].as_array().unwrap().len(), 1);
    let row = &data["jobs"][0];
    assert_eq!(row["total"], 4);
    assert_eq!(row["held"], held);
    assert_eq!(row["queued"], 4 - held);
    for k in ["received", "verified", "pending_audit", "exhausted"] {
        assert_eq!(row[k], 0);
    }
    for k in ["settled", "published", "artifact_ready"] {
        assert_eq!(row[k], false);
    }
    eprintln!(
        "review screen {stage} queued={} held={held} received=0 verified=0",
        4 - held
    );
}
