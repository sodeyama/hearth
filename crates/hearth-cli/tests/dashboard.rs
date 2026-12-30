use std::process::{Command, Output};

fn snapshot(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hearth"))
        .args(["tui", "--once"])
        .args(args)
        .env("HEARTH_IDENTITY", "NO_MEMBER")
        .env("HEARTH_BROKER", "INVALID")
        .output()
        .unwrap()
}

#[test]
fn redirected_invocation_keeps_the_cli_usage_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_hearth")).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let help = String::from_utf8(output.stderr).unwrap();
    assert!(help.contains("Usage: hearth"));
    assert!(!help.contains("checking membership"));
}

#[test]
fn joining_does_not_create_a_key_or_offer_a_worker() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("private-test-key");
    let render = || {
        Command::new(env!("CARGO_BIN_EXE_hearth"))
            .args(["tui", "--once", "--identity"])
            .arg(&path)
            .env("HEARTH_BROKER", "INVALID")
            .output()
            .unwrap()
    };
    let first = render();
    assert!(first.status.success());
    let page = String::from_utf8(first.stdout).unwrap();
    assert!(page.contains("hearth tui --profile NAME"));
    assert!(page.contains("Send only the public key"));
    assert!(page.contains("does not enroll a device or offer compute"));
    assert!(!page.contains("private-test-key"));
    assert!(!path.exists());

    #[cfg(unix)]
    std::os::unix::fs::symlink(home.path().join("missing"), &path).unwrap();
    #[cfg(not(unix))]
    std::fs::create_dir(&path).unwrap();
    let unavailable = render();
    assert!(!unavailable.status.success());
    let page = String::from_utf8(unavailable.stdout).unwrap();
    assert!(page.contains("Cannot confirm membership"));
    assert!(!page.contains("keygen") && !page.contains("private-test-key"));
}

#[test]
fn examples_are_isolated_and_targets_are_exclusive() {
    let setup = snapshot(&[]);
    assert!(setup.status.success());
    assert!(
        String::from_utf8(setup.stdout)
            .unwrap()
            .contains("First run")
    );
    for flag in ["--job", "--review"] {
        let missing = snapshot(&[flag, "unknown"]);
        assert!(!missing.status.success());
        let text = String::from_utf8(missing.stdout).unwrap();
        assert!(text.contains("Target unavailable") && !text.contains("First run"));
    }
    let idle = snapshot(&["--demo", "idle"]);
    let text = String::from_utf8(idle.stdout).unwrap();
    assert!(idle.status.success() && text.contains("sample data"));
    assert!(!text.contains("online"));
    for (args, expected) in [
        (vec!["--demo"], "Verified 6/10"),
        (vec!["--demo", "worker"], "managed worker ON"),
        (
            vec!["--demo", "stop", "--job", "J42"],
            "managed worker STOPPING",
        ),
        (vec!["--demo", "publication"], "Publication report due"),
        (vec!["--demo", "draft"], "Draft D7"),
        (
            vec!["--demo", "publication", "--review", "D7"],
            "Requested draft",
        ),
        (vec!["--demo", "several", "--job", "J43"], "Verified 0/1"),
        (vec!["--demo", "offline"], "OFFLINE / stale"),
    ] {
        let run = snapshot(&args);
        let text = String::from_utf8(run.stdout).unwrap();
        assert!(run.status.success(), "{args:?}");
        assert!(text.contains("DEMO") && text.contains(expected), "{text}");
        assert!(!text.contains("INVALID") && !text.contains("NO_MEMBER"));
    }
    let bad = snapshot(&["--demo", "publication", "--job", "unknown"]);
    let text = String::from_utf8(bad.stdout).unwrap();
    assert!(!bad.status.success());
    assert!(!text.contains("J42") && !text.contains("D7"));
    assert!(text.contains("Target unavailable"));
    assert!(
        !snapshot(&["--job", "J42", "--review", "D7", "--demo", "draft"])
            .status
            .success()
    );
}
