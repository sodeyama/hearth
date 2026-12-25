//! The `hearth` binary as a shell sees it.

use std::process::{Command, Stdio};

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
