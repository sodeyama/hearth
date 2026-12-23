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
