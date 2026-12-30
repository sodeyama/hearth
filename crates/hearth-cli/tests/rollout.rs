use hearth_client::{
    auth::sha256_hex,
    introduction::Guild,
    managed::{Account, ScopeDraft},
};
use hearth_core::{SecretKey, parse_manifest_toml};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn request(mode: &str) -> Value {
    json!({"name":"PRIVATE \"文\"","author":"github:reader","guild":"lab.example",
        "publish_target":"hf://datasets/reader/results","license":"CC-BY-4.0",
        "model":"qwen-0.5b","dataset":"gsm-hard","rollouts_per_prompt":4,
        "max_tokens":512,"shard_size":100,"mode":mode})
}

fn run(raw: &[u8], out: Option<&Path>, success: bool) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hearth"));
    cmd.env_clear().args(["rollout", "--input", "-", "--json"]);
    if let Some(target) = out {
        cmd.arg("--out").arg(target);
    }
    let mut process = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process.stdin.take().unwrap().write_all(raw).unwrap();
    let result = process.wait_with_output().unwrap();
    assert_eq!(result.status.success(), success);
    assert!(result.stderr.is_empty());
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(!text.contains("PRIVATE") && !text.contains("reader") && !text.contains("lab.example"));
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["version"], 1);
    assert_eq!(value["ok"], success);
    value
}

#[test]
fn quoted_manifest_is_exactly_the_file_reviewed_by_the_existing_validator() {
    for model in ["qwen-0.5b", "qwen-7b"] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("PRIVATE.toml");
        let mut r = request("guild");
        r["model"] = model.into();
        let input = serde_json::to_vec(&r).unwrap();
        let quote = run(&input, None, true);
        assert_eq!(quote["stored"], false);
        let saved = run(&input, Some(&path), true);
        assert_eq!(saved["stored"], true);
        assert_eq!(saved["manifest_sha256"], quote["manifest_sha256"]);
        assert_eq!(saved["state"], "manifest");
        let raw = fs::read_to_string(&path).unwrap();
        assert_eq!(saved["manifest_sha256"], sha256_hex(raw.as_bytes()));
        let m = parse_manifest_toml(&raw).unwrap();
        assert!(!m.scheduling.peers);
        assert_eq!(m.metadata.name, r["name"]);
        assert_eq!(m.workload.dataset_items, 1319);
        assert_eq!(m.workload.model_revision.len(), 40);
        let q = &saved["quote"];
        assert_eq!(q["shards"], 14);
        assert_eq!(q["answers"], 5276);
        assert_eq!(q["estimated_ncu"], m.estimated_ncu());
        assert!(q["escrow_ncu"].is_null() && q["enforced_cap_ncu"].is_null());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        run(&input, Some(&path), false);
        assert_eq!(fs::read_to_string(path).unwrap(), raw);
    }
}

#[test]
fn private_templates_need_explicit_writers_and_never_parse_as_guild_manifests() {
    let key = |i| SecretKey::from_seed([i; 32]).public_key();
    let who = Account {
        member: "github:reader@lab.example".into(),
        key: key(1),
        guild: Guild {
            domain: "lab.example".into(),
            key: key(2),
        },
    };
    let writer = format!(
        "\n[[scheduling.assignment.writers]]\nguild = {{ domain = 'lab.example', key = '{}' }}\nmember = 'github:helper@lab.example'\nkey = '{}'\n",
        key(2),
        key(3)
    );
    for mode in ["named", "automatic"] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private.toml");
        let saved = run(
            &serde_json::to_vec(&request(mode)).unwrap(),
            Some(&path),
            true,
        );
        assert_eq!(saved["state"], "template");
        assert_eq!(saved["mode"], mode);
        assert_eq!(saved["reserved"], false);
        assert_eq!(saved["submitted"], false);
        let raw = fs::read_to_string(path).unwrap();
        assert!(!raw.contains("peers") && !raw.contains("writers"));
        assert!(parse_manifest_toml(&raw).is_err());
        assert!(ScopeDraft::preview(&raw, &who).is_none());
        let complete = ScopeDraft::preview(&(raw + &writer), &who).unwrap();
        assert_eq!(
            serde_json::to_value(complete.assignment.mode).unwrap(),
            mode
        );
        assert_eq!(
            complete.quote.estimated_ncu,
            saved["quote"]["estimated_ncu"]
        );
        assert_eq!(complete.quote.audit_ncu, saved["quote"]["audit_ncu"]);
    }
}

#[test]
fn invalid_or_extended_fields_never_write_a_file() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("PRIVATE.toml");
    for (field, value) in [
        ("license", json!("closed")),
        ("author", json!("")),
        ("guild", json!("invalid")),
        ("publish_target", json!("")),
        ("dataset", json!("unknown")),
        ("model", json!("custom")),
        ("dataset_items", json!(1000)),
        ("mode", json!("everyone")),
        ("max_tokens", json!(32769)),
        ("rollouts_per_prompt", json!(0)),
        ("shard_size", json!(0)),
        ("peers", json!(true)),
        ("script", json!("PRIVATE")),
        ("model_revision", json!("main")),
        ("runtimes", json!([])),
    ] {
        let mut r = request("named");
        r[field] = value;
        run(&serde_json::to_vec(&r).unwrap(), Some(&path), false);
        assert!(!path.exists());
    }
    let mut padded = serde_json::to_vec(&request("guild")).unwrap();
    padded.resize(8192, b' ');
    run(&padded, None, true);
    padded.push(b' ');
    run(&padded, Some(&path), false);
    assert!(!path.exists());
}
