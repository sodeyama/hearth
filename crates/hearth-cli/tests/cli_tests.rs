//! The `hearth` binary as a shell sees it.

use std::process::{Command, Stdio};

#[test]
fn a_host_observation_is_local_and_cannot_certify_managed_intake() {
    let root = tempfile::tempdir().unwrap();
    let run = |n: &str| {
        Command::new(env!("CARGO_BIN_EXE_hearth"))
            .current_dir(root.path())
            .env_clear()
            .args(["managed", "host-check", "--samples", n, "--json"])
            .output()
            .unwrap()
    };
    for bad in ["0", "1", "601", "-1", "abc"] {
        assert!(!run(bad).status.success());
    }
    let out = run("2");
    assert!(out.status.success() && out.stderr.is_empty());
    let data: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(data["ok"], true);
    assert_eq!(data["version"], 1);
    assert_eq!(data["requested"], 2);
    assert_eq!(data["managed_intake"], false);
    assert_eq!(data["supported"], false);
    assert_eq!(data["wake_fence"], "unverified");
    assert_eq!(data["handoff"], "unverified");
    assert_eq!(data["exclusive_pool"], "unverified");
    assert_eq!(
        data.get("shutdown_bound_ms"),
        Some(&serde_json::Value::Null)
    );
    if cfg!(target_os = "linux") {
        assert_ne!(data["observation"], "unsupported");
    } else {
        assert_eq!(data["observation"], "unsupported");
        assert_eq!(data["accepted"], 0);
        assert!(data["max_gap_ms"].is_null());
    }
    let fields = [
        "version",
        "ok",
        "observation",
        "accepted",
        "requested",
        "sleep_modes",
        "max_gap_ms",
        "supported",
        "managed_intake",
        "exclusive_pool",
        "wake_fence",
        "handoff",
        "shutdown_bound_ms",
    ];
    assert_eq!(data.as_object().unwrap().len(), fields.len());
    assert!(fields.iter().all(|key| data.get(*key).is_some()));
    assert!(root.path().read_dir().unwrap().next().is_none());
}

#[test]
fn one_gpu_yields_a_private_id_without_echoing_the_inventory() {
    use std::io::Write;

    let uuid = "GPU-00010203-0405-0607-0809-0a0b0c0d0e0f";
    let pool = "70bb36d3f194a96442e1565b05a2080faabafc3abf186177ecccc0dc6393add4";
    let dir = tempfile::tempdir().unwrap();
    let run = |report: &str, json: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_hearth"));
        cmd.env_clear()
            .current_dir(dir.path())
            .args(["managed", "nvidia-pool"]);
        if json {
            cmd.arg("--json");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(report.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.stderr.is_empty());
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains(uuid));
        assert!(dir.path().read_dir().unwrap().next().is_none());
        (out.status.code().unwrap(), text)
    };
    assert_eq!(run(uuid, false), (0, format!("{pool}\n")));
    let (code, text) = run(&format!("{uuid}\n"), true);
    assert_eq!(code, 0);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        serde_json::json!({"version":1,"ok":true,"pool":pool,"reserved":false,"managed_intake":false})
    );
    for bad in ["", "0", &format!("{uuid}\n{uuid}\n")] {
        let (code, text) = run(bad, true);
        assert_eq!(code, 2);
        assert!(text.contains("invalid_input") && !text.contains(pool));
    }
}

#[test]
fn a_reader_that_stops_early_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = Command::new(env!("CARGO_BIN_EXE_hearth"))
        .args(["keygen", "--handle", "github:alice"])
        .args(["--guild", "guild.test.example", "--out"])
        .arg(dir.path().join("alice.key"))
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
}

#[test]
fn a_key_is_only_made_for_a_handle_that_a_guild_can_accept() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("alice.key");
    let keygen = |handle| {
        Command::new(env!("CARGO_BIN_EXE_hearth"))
            .args([
                "keygen",
                "--guild",
                "guild.test.example",
                "--handle",
                handle,
            ])
            .arg("--out")
            .arg(&out)
            .output()
            .unwrap()
    };
    let refused = keygen("alice@lab.example");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success() && !out.exists());
    assert!(stderr.contains("domain:<host>/<user>"), "{stderr}");
    assert!(keygen("domain:lab.example/alice").status.success() && out.exists());
}
