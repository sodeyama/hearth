use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use chrono::Utc;
use serde_json::{Value, json};

fn agent(file: Option<&Path>, request: &[u8], ok: bool) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hearth"));
    command
        .args(["agent", "--json"])
        .env("HEARTH_IDENTITY", "PRIVATE");
    if let Some(path) = file {
        command.arg("--summary").arg(path);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(request).unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.success(), ok);
    assert!(result.stderr.is_empty());
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(!text.contains("PRIVATE"));
    let response: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(response["version"], 1);
    assert_eq!(response["ok"], ok);
    response
}

#[test]
fn one_offer_does_not_allow_another_or_a_write() {
    let caps = br#"{"op":"hearth_capabilities"}"#;
    assert_eq!(agent(None, caps, true)["mode"], "off");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("PRIVATE");
    let now = Utc::now().timestamp();
    let id = "a".repeat(32);
    let mut summary = json!({
        "version":1,"observed_at":now,"expires_at":now+60,
        "job":{"job_id":id,"total":4,"verified":1,"open":3,"audited":0,"failed":0,
        "doubtful":0,"closed":false,"cancelled":false,"artifact_ready":false,"next":"wait"}
    });
    let run = |q: Value, ok| agent(Some(&path), q.to_string().as_bytes(), ok);
    let list = json!({"op":"hearth_list_jobs"});
    std::fs::write(&path, summary.to_string()).unwrap();
    let current = run(list.clone(), true);
    assert_eq!(current["jobs"][0]["job_id"], id);
    let get = json!({"op":"hearth_get_job","job_id":id});
    assert_eq!(run(get.clone(), true)["job"], current["jobs"][0]);
    let same = run(
        json!({"op":"hearth_changes","job_id":id,"cursor":current["cursor"]}),
        true,
    );
    assert_eq!(same["changed"], false);
    for q in [
        json!({"op":"hearth_submit","job_id":id}),
        json!({"op":"hearth_get_job","job_id":"b".repeat(32)}),
        json!({"op":"hearth_list_jobs","broker":"https://PRIVATE"}),
        json!({"op":"hearth_capabilities","path":"PRIVATE"}),
    ] {
        run(q, false);
    }
    agent(Some(&path), &vec![b'x'; 17000], false);
    for (field, value) in [
        ("expires_at", json!(now)),
        ("expires_at", json!(now + 901)),
        ("observed_at", json!(now + 300)),
        ("body", json!("PRIVATE")),
        ("live", json!(true)),
    ] {
        let mut bad = summary.clone();
        bad[field] = value;
        std::fs::write(&path, bad.to_string()).unwrap();
        run(list.clone(), false);
    }
    summary["job"]["job_id"] = "PRIVATE".into();
    std::fs::write(&path, summary.to_string()).unwrap();
    run(get, false);
}

#[test]
fn only_a_fixed_template_can_be_proposed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("offer.json");
    let now = Utc::now().timestamp();
    let template = "b".repeat(32);
    let draft = "a".repeat(32);
    let summary = json!({
        "version":1,"observed_at":now,"expires_at":now+60,
        "proposal":{"template":template,"draft_id":draft,"shards":3,"estimated_ncu":0.75},
    });
    std::fs::write(&path, summary.to_string()).unwrap();
    let run = |q: Value, ok| agent(Some(&path), q.to_string().as_bytes(), ok);
    let caps = run(json!({"op":"hearth_capabilities"}), true);
    assert_eq!(caps["template"], template);
    let request = json!({"op":"hearth_prepare","template":template});
    let result = run(request.clone(), true);
    assert_eq!(result["draft_id"], draft);
    assert_eq!(result["submitted"], false);
    assert_eq!(result, run(request, true));
    assert_eq!(
        result,
        run(json!({"op":"hearth_get_draft","draft_id":draft}), true)
    );
    for q in [
        json!({"op":"hearth_prepare","template":draft}),
        json!({"op":"hearth_prepare","template":template,"peers":true}),
        json!({"op":"hearth_prepare","template":template,"code":"PRIVATE"}),
        json!({"op":"hearth_get_draft","draft_id":template}),
        json!({"op":"hearth_list_jobs"}),
    ] {
        run(q, false);
    }
}
