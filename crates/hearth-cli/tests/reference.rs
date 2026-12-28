use serde_json::Value;
use std::process::{Command, Stdio};
use tempfile::tempdir;

fn read(args: &[&str], with_env: bool) -> String {
    let tmp = tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hearth"));
    cmd.env_clear()
        .args(args)
        .current_dir(tmp.path())
        .stdin(Stdio::null());
    if with_env {
        for name in ["HEARTH_IDENTITY", "HEARTH_BROKER", "HEARTH_INBOX", "HOME"] {
            cmd.env(name, "PRIVATE_VALUE");
        }
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    assert!(out.stderr.is_empty());
    assert!(tmp.path().read_dir().unwrap().next().is_none());
    let body = String::from_utf8(out.stdout).unwrap();
    assert!(!body.contains("PRIVATE_VALUE") && !body.contains('\x1b'));
    body
}

#[test]
fn one_offline_reference_covers_both_programs() {
    let plain = read(&["-h"], false);
    assert_eq!(plain, read(&["--help"], true));
    assert_eq!(plain, read(&["help"], false));
    let raw = read(&["-h", "--json"], true);
    assert_eq!(raw, read(&["--json", "--help"], false));
    let obj: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(obj["version"], 1);
    assert_eq!(obj["ok"], true);
    let paths = obj["data"]["commands"].as_array().unwrap();
    for item in paths {
        let path = item["path"].as_str().unwrap();
        assert!(plain.contains(&format!("--- {path} ---")));
        assert!(plain.contains(item["help"].as_str().unwrap().trim_end()));
    }
    for name in [
        "hearth status",
        "hearth handoff",
        "hearthd peer key",
        "hearthd publication confirm",
    ] {
        assert!(paths.iter().any(|c| c["path"] == name));
    }
    assert!(plain.contains("HEARTH_BROKER"));
    assert!(plain.contains("brew install"));
}
#[test]
fn focused_help_does_not_run_a_command_or_leak_environment() {
    let txt = read(&["tui", "-h"], true);
    assert!(txt.contains("HEARTH_INBOX") && !txt.contains("hearthd worker"));
    assert_eq!(txt, read(&["help", "tui"], false));
    let cmd: Value =
        serde_json::from_str(&read(&["help", "hearthd", "peer", "key", "--json"], false)).unwrap();
    assert_eq!(cmd["data"]["commands"][0]["path"], "hearthd peer key");
    let focused = read(&["status", "--help", "--json"], true);
    assert!(focused.contains("HEARTH_IDENTITY"));
}
#[test]
fn schema_is_available_without_a_profile() {
    let catalog: Value = serde_json::from_str(&read(&["--help", "--json"], true)).unwrap();
    let schema: Value =
        serde_json::from_str(&read(&["config", "schema", "--json"], false)).unwrap();
    let fields = &schema["data"]["settings"];
    assert_eq!(catalog["data"]["settings"], *fields);
    let text = read(&["-h"], true);
    for field in fields.as_array().unwrap() {
        assert!(text.contains(field["key"].as_str().unwrap()));
    }
    let filtered = read(&["config", "schema", "--role", "worker"], true);
    assert!(filtered.contains("worker.runtimes[].runner"));
    assert!(!filtered.contains("controller.listen"));
}
