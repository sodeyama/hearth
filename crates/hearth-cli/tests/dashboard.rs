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
fn examples_are_isolated_and_targets_are_exclusive() {
    let setup = snapshot(&[]);
    assert!(setup.status.success());
    assert!(
        String::from_utf8(setup.stdout)
            .unwrap()
            .contains("First run")
    );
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
