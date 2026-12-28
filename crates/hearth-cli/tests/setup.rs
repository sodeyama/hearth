#![cfg(any(target_os = "macos", target_os = "linux"))]
use serde_json::Value;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use tempfile::tempdir;

fn run(root: &std::path::Path, args: &[&str], status: i32, stdin: &str) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_hearth"))
        .env_clear()
        .env("HEARTH_HOME", root)
        .current_dir(root)
        .args(args)
        .arg("--json")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(status),
        "{args:?} {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains("SENSITIVE"));
    let mut v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["version"], 1);
    assert_eq!(v["ok"], status == 0);
    if status == 0 {
        v["data"].take()
    } else {
        assert!(v["error"]["code"].is_string());
        v["error"].take()
    }
}

#[test]
fn setup_needs_no_daemon_and_leaves_compute_off() {
    let dir = tempdir().unwrap();
    let invoke = |args: &[&str], code| run(dir.path(), args, code, "");
    let setup = [
        "setup",
        "plan",
        "--profile",
        "solo",
        "--role",
        "controller,worker,console",
        "--set",
        "controller.domain=solo.example",
        "--set",
        "console.identity=SENSITIVE",
        "--out",
        "new.plan",
    ];
    let plan = invoke(&setup, 0);
    let file = dir.path().join("new.plan");
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(
        !String::from_utf8(std::fs::read(&file).unwrap())
            .unwrap()
            .contains("SENSITIVE")
    );
    invoke(&setup, 2);
    let id = plan["request_id"].as_str().unwrap();
    let status = ["operation", "status", "--profile", "solo", id];
    assert_eq!(invoke(&status, 0)["status"], "pending");
    invoke(&["setup", "status", "--profile", "solo"], 3);
    invoke(
        &[
            "config",
            "validate",
            "--profile",
            "solo",
            "--plan",
            "new.plan",
        ],
        0,
    );
    let diff = invoke(
        &["config", "diff", "--profile", "solo", "--plan", "new.plan"],
        0,
    );
    assert_eq!(diff["changes"].as_array().unwrap().len(), 2);
    let apply = ["setup", "apply", "--profile", "solo", "--plan", "new.plan"];
    let result = invoke(&apply, 0);
    assert_eq!(result["intake"], "off");
    assert_eq!(result["revision"], 1);
    assert_eq!(invoke(&apply, 0), result);
    assert_eq!(invoke(&status, 0), result);
    let read = [
        "config",
        "get",
        "--profile",
        "solo",
        "console.refresh_secs",
        "--effective",
    ];
    assert_eq!(invoke(&read, 0)["value"], 5);
    let path = [
        "config",
        "get",
        "--profile",
        "solo",
        "console.identity",
        "--effective",
    ];
    assert_eq!(invoke(&path, 0)["redacted"], true);
    assert!(!dir.path().join("SENSITIVE").exists());
    assert!(!dir.path().join("profiles-v1/instances").exists());
}

#[test]
fn no_prompt_for_a_protected_change_and_no_implicit_approval() {
    let dir = tempdir().unwrap();
    let invoke = |args: &[&str], code, stream: &str| run(dir.path(), args, code, stream);
    invoke(
        &["setup", "plan", "--role", "worker", "--bad-SENSITIVE"],
        2,
        "",
    );
    assert!(!dir.path().join("profiles-v1").exists());
    let plan = invoke(
        &[
            "setup",
            "plan",
            "--profile",
            "node",
            "--role",
            "controller",
            "--set",
            "controller.listen=0.0.0.0:7717",
        ],
        0,
        "",
    );
    let apply = ["setup", "apply", "--profile", "node", "--plan", "-"];
    let body = plan.to_string();
    assert_eq!(invoke(&apply, 7, &body)["code"], "approval_required");
    invoke(&["approve", "--profile", "node", "--plan", "-"], 0, &body);
    let mut other = plan.clone();
    other["expires_at"] = 0.into();
    invoke(&apply, 6, &other.to_string());
    assert_eq!(invoke(&apply, 0, &body)["intake"], "off");
}

#[test]
fn first_time_settings_can_be_configured_reviewed_and_reset_from_the_reference() {
    let dir = tempdir().unwrap();
    let run = |args: &[&str], code, body: &str| run(dir.path(), args, code, body);
    let help = run(&["-h"], 0, "");
    let list = help["settings"].as_array().unwrap();
    let mut changes = Vec::new();
    let mut restore = Vec::new();
    for item in list {
        let key = item["key"].as_str().unwrap();
        if item["setter"] != key {
            continue;
        }
        let value = match key {
            "controller.domain" => serde_json::json!("test.example"),
            "controller.data_dir" => "state".into(),
            "controller.approved_runtimes" => serde_json::json!([help["runtimes"][0]["reference"]]),
            "controller.peers" => serde_json::json!([{
                "domain":"other.example",
                "public_key":hearth_core::SecretKey::from_seed([7;32]).public_key(),
                "broker":"https://other.example","max_open_shards":4,
                "credit_limit_ncu":0.0,"primitives":["eval.shard"],"closing":true
            }]),
            "worker.identity" => "worker.key".into(),
            "worker.vram_gb" => 16.into(),
            "worker.runtimes" => serde_json::json!([help["runtimes"][0]]),
            "worker.thermal_stop" => "fair".into(),
            "worker.load_limit" => 70.into(),
            "worker.label" => "node".into(),
            "worker.memory_budget_mib" => 1024.into(),
            "worker.recipients" | "worker.visibility" => {
                serde_json::json!(["github:alice@test.example"])
            }
            "worker.schedule" => {
                serde_json::json!([{"days":[1,2],"start":"20:00","end":"23:30","utc_offset_minutes":540}])
            }
            "console.broker_key" => hearth_core::SecretKey::from_seed([8; 32])
                .public_key()
                .into(),
            "console.identity" => "member.key".into(),
            "console.inbox" => "proposals".into(),
            _ => item["default"].clone(),
        };
        assert!(!value.is_null(), "missing sample {key}");
        let raw = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        changes.push(format!("{key}={raw}"));
        restore.push(key);
    }
    let setup = run(
        &[
            "setup",
            "plan",
            "--profile",
            "test",
            "--role",
            "controller,worker,console",
        ],
        0,
        "",
    );
    run(
        &["setup", "apply", "--profile", "test", "--plan", "-"],
        0,
        &setup.to_string(),
    );
    let mut set = vec!["config", "set", "--profile", "test", "--if-revision", "1"];
    set.extend(changes.iter().map(String::as_str));
    let all = run(&set, 0, "");
    let approve = ["approve", "--profile", "test", "--plan", "-"];
    let apply = ["config", "apply", "--profile", "test", "--plan", "-"];
    run(&approve, 0, &all.to_string());
    let ack = run(&apply, 0, &all.to_string());
    assert_eq!(ack, run(&apply, 0, &all.to_string()));
    run(&set, 6, "");
    let list = ["config", "list", "--profile", "test", "--effective"];
    let values = run(&list, 0, "");
    let values = values["settings"].as_array().unwrap();
    assert_eq!(values.len(), changes.len());
    assert!(
        values
            .iter()
            .all(|v| v["stored"] == true && v["observed"].is_null())
    );
    assert!(
        values
            .iter()
            .any(|v| v["key"] == "console.identity" && v["redacted"] == true)
    );
    let mut unset = vec!["config", "unset", "--profile", "test"];
    unset.extend(restore);
    let reset = run(&unset, 0, "");
    run(&approve, 0, &reset.to_string());
    run(&apply, 0, &reset.to_string());
    assert!(
        run(&list, 0, "")["settings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["stored"] == false)
    );
}

#[test]
fn migrations_keep_original_files_and_separate_redacted_snapshots_from_backups() {
    let dir = tempdir().unwrap();
    let run = |args: &[&str], code, body: &str| run(dir.path(), args, code, body);
    let sample = include_str!("../../../examples/guild.toml");
    let original = dir.path().join("before.toml");
    std::fs::write(&original, sample).unwrap();
    let preview = run(
        &[
            "config",
            "import",
            "--input",
            "before.toml",
            "--format",
            "guild-toml",
            "--profile",
            "club",
        ],
        0,
        "",
    );
    let plan = preview.to_string();
    run(&["approve", "--profile", "club", "--plan", "-"], 0, &plan);
    run(
        &["config", "apply", "--profile", "club", "--plan", "-"],
        0,
        &plan,
    );
    let redacted = run(&["config", "export", "--profile", "club"], 0, "");
    assert!(redacted["settings"].get("controller.data_dir").is_none());
    let import = [
        "config",
        "import",
        "--profile",
        "club",
        "--input",
        "-",
        "--format",
        "json",
    ];
    run(&import, 2, &redacted.to_string());
    let full = [
        "config",
        "export",
        "--profile",
        "club",
        "--out",
        "backup",
        "--local",
    ];
    run(&full, 0, "");
    run(&full, 3, "");
    let backup = dir.path().join("backup");
    assert_eq!(
        backup.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let unchanged = run(&import, 0, &std::fs::read_to_string(backup).unwrap());
    assert_eq!(unchanged["changes"], serde_json::json!([]));
    run(
        &[
            "config",
            "export",
            "--profile",
            "club",
            "--format",
            "guild-toml",
            "--out",
            "after.toml",
            "--local",
        ],
        0,
        "",
    );
    let cfg = hearth_daemon::GuildConfig::load(&dir.path().join("after.toml")).unwrap();
    assert_eq!(cfg.data_dir.file_name().unwrap(), "guild-data");
    assert_eq!(
        cfg.data_dir.parent().unwrap().canonicalize().unwrap(),
        dir.path().canonicalize().unwrap()
    );
    assert_eq!(std::fs::read_to_string(original).unwrap(), sample);
}

#[test]
fn checks_are_offline_unless_the_owner_supplies_the_exact_console_binding() {
    use hearth_client::Credentials;
    use hearth_core::SecretKey;
    use std::io::{ErrorKind, Read};
    use std::net::TcpListener;
    use std::time::Duration;
    let dir = tempdir().unwrap();
    let run = |args: &[&str], code, body: &str| run(dir.path(), args, code, body);
    let key = Credentials::new(
        "github:member",
        "guild.example",
        SecretKey::from_seed([4; 32]),
    );
    key.create(&dir.path().join("SENSITIVE.key")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let plan = run(
        &[
            "setup",
            "plan",
            "--profile",
            "all",
            "--role",
            "worker,controller,console",
            "--set",
            "console.identity=SENSITIVE.key",
            "--set",
            &format!("console.broker={url}"),
        ],
        0,
        "",
    );
    run(
        &["setup", "apply", "--profile", "all", "--plan", "-"],
        0,
        &plan.to_string(),
    );
    let report = run(&["doctor", "--profile", "all"], 0, "");
    assert_eq!(report["checks"].as_array().unwrap().len(), 3);
    assert_eq!(report["network_checked"], false);
    let verify = |host: &str, guild: &str, status| {
        run(
            &[
                "doctor",
                "--profile",
                "all",
                "--role",
                "console",
                "--connect",
                "--expect-broker",
                host,
                "--expect-guild",
                guild,
            ],
            status,
            "",
        )
    };
    verify(&url, "unrelated.example", 6);
    verify("https://ignored.example", "guild.example", 6);
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    let reply = std::thread::spawn(move || {
        for _ in 0..300 {
            if let Ok((mut stream, _)) = listener.accept() {
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut received = vec![];
                let mut buffer = [0u8; 1024];
                while !received.windows(4).any(|s| s == b"\r\n\r\n") {
                    let n = stream.read(&mut buffer).unwrap();
                    assert!(n > 0 && received.len() < 65536);
                    received.extend_from_slice(&buffer[..n]);
                }
                assert!(received.starts_with(b"GET /v1/members/me "));
                let body =
                    serde_json::json!({"member_id":key.identity.canonical_id(),"balance_ncu":0.0,
                       "reserved_ncu":0.0,"open_cases":0,"suspended":false})
                    .to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no membership probe")
    });
    assert_eq!(
        verify(&url, "guild.example", 0)["checks"][0]["membership"],
        "confirmed"
    );
    reply.join().unwrap();
}
