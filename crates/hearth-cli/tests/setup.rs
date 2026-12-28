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
