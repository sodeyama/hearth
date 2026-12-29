#![cfg(target_os = "macos")]

use hearth_daemon::Sandbox;
use std::{env, process::Command};

#[test]
#[ignore = "started inside the fixed test process"]
fn local_child() {
    let current = env::current_exe().unwrap();
    let child = Command::new(current).arg("--list").output();
    match child {
        Ok(out) if out.status.success() => println!("child started"),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => println!("child denied"),
        other => panic!("unexpected result: {other:?}"),
    }
}

#[tokio::test]
async fn one_watched_process_cannot_create_a_second_one() {
    let model = tempfile::tempdir().unwrap();
    let sandbox = Sandbox::create().unwrap();
    let current = env::current_exe().unwrap();
    let single = sandbox
        .single_process(&current, current.parent().unwrap(), model.path())
        .unwrap();
    for (mut cmd, expected) in [
        (tokio::process::Command::new(&current), "child started"),
        (single, "child denied"),
    ] {
        let result = cmd
            .args(["--exact", "local_child", "--ignored", "--nocapture"])
            .output()
            .await
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stdout).contains(expected),
            "{result:?}"
        );
    }
}
