use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::Duration;

use hearth_client::Credentials;
use hearth_core::SecretKey;
use serde_json::{Value, json};

const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ME: &str = "github:alice@home.example";

fn job(id: &str, who: &str) -> Value {
    json!({
        "job_id":id,"requester_id":who,"name":"PRIVATE\u{1b}[2J",
        "submitted_at":"2026-01-01T00:00:00Z","cancelled":false,
        "shards":{"total":4,"open":1,"verified":2,"failed":1,"audited":1},
        "escrow":{"status":"locked","locked_ncu":1.0,"publish_target":"PRIVATE"}
    })
}

fn query(args: &[&str], payload: Value, code: i32) -> Value {
    during_request(args, payload, code, false)
}

fn during_request(args: &[&str], payload: Value, code: i32, replace_key: bool) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identity.key");
    Credentials::new(
        "github:alice",
        "home.example",
        SecretKey::from_seed([3; 32]),
    )
    .create(&path)
    .unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_hearth"))
        .args(args)
        .arg(if args[0] == "watch" {
            "--jsonl"
        } else {
            "--json"
        })
        .arg("--identity")
        .arg(&path)
        .arg("--broker")
        .arg(format!("http://{}", server.local_addr().unwrap()))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    server.set_nonblocking(true).unwrap();
    let start = std::time::Instant::now();
    let mut stream = loop {
        match server.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    start.elapsed() < Duration::from_secs(10)
                        && child.try_wait().unwrap().is_none()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("{e}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    for line in BufReader::new(&stream).lines() {
        if line.unwrap().is_empty() {
            break;
        }
    }
    if replace_key {
        std::fs::rename(&path, dir.path().join("old.key")).unwrap();
        Credentials::new(
            "github:alice",
            "home.example",
            SecretKey::from_seed([4; 32]),
        )
        .create(&path)
        .unwrap();
    }
    let body = payload.to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    drop(stream);
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(code));
    assert!(result.stderr.is_empty());
    let line = String::from_utf8(result.stdout).unwrap();
    assert!(!line.contains("PRIVATE") && !line.contains("github:"));
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["version"], 1);
    v
}

#[test]
fn rotating_the_key_before_the_reply_withholds_the_observation() {
    for args in [vec!["status", ID], vec!["watch", ID, "--once"]] {
        let mine = job(ID, ME);
        assert!(during_request(&args, mine.clone(), 0, false)["job"].is_object());
        let denied = during_request(&args, mine, 3, true);
        assert_eq!(denied["error"], "unavailable");
        assert!(denied.get("job").is_none());
    }
}

#[test]
fn machine_output_is_scoped_and_checks_the_response() {
    let mine = job(ID, ME);
    let other = job(&"b".repeat(32), "github:bob@home.example");
    let view = query(&["status"], json!([other, mine]), 0);
    assert_eq!(view["jobs"].as_array().unwrap().len(), 1);
    let current = query(&["status", ID], mine.clone(), 0);
    assert_eq!(current["job"], view["jobs"][0]);
    assert_eq!(current["job"]["shards"]["verified"], 2);
    assert_eq!(current["job"]["shards"]["audited"], 1);
    assert_eq!(current["job"]["assignment_reason"], "unsupported");
    let sample = query(&["watch", ID, "--once"], mine.clone(), 0);
    assert_eq!(sample["kind"], "snapshot");
    assert_eq!(sample["seq"], 1);
    assert_eq!(sample["job"], current["job"]);
    for bad in [
        other,
        job(ID, "github:bob@home.example"),
        job(&"b".repeat(32), ME),
    ] {
        assert_eq!(query(&["status", ID], bad, 3)["error"], "unavailable");
    }
    let mut invalid = mine;
    invalid["shards"]["verified"] = json!(u32::MAX);
    assert_eq!(
        query(&["status", ID], invalid, 5)["error"],
        "invalid_response"
    );
}

#[test]
fn validate_preserves_human_output_and_keeps_errors_private() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_hearth"))
            .args(args)
            .output()
            .unwrap()
    };
    let path = "../../examples/dry-run.hearth.toml";
    assert!(run(&["validate", path]).stdout.starts_with(b"[VALID]"));
    let valid = run(&["validate", path, "--json"]);
    assert_eq!(
        serde_json::from_slice::<Value>(&valid.stdout).unwrap()["manifest"]["shards"],
        4
    );
    for args in [
        vec!["validate", "--json", "PRIVATE"],
        vec!["validate", "--json"],
        vec!["balance", "--json", "--identity", "PRIVATE"],
    ] {
        let output = run(&args);
        assert!(!output.status.success() && output.stderr.is_empty());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE"));
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["ok"],
            false
        );
    }
}
