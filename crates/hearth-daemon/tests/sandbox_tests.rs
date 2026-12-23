//! What a compromised runtime could do on macOS.
//!
//! The test runs its own binary again inside the sandbox and lets it try.
#![cfg(target_os = "macos")]

use std::io::{self, ErrorKind};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs, ptr};

use hearth_daemon::Sandbox;

const SECRET: &str = "HEARTH_TEST_SECRET=hunter2";

/// Arguments and environment of another process.
fn process_arguments(pid: i32) -> io::Result<Vec<u8>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut buffer = vec![0_u8; 1 << 20];
    let mut size = buffer.len();
    // SAFETY: `name` and `buffer` outlive the call and `size` is the buffer's.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &raw mut size,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    buffer.truncate(size);
    Ok(buffer)
}

/// Not a test of its own: `attempts` runs it, with and without a sandbox.
#[test]
#[ignore = "started by the other test"]
fn probe() {
    let var = |name: &str| env::var(name).unwrap();
    let outside = PathBuf::from(var("OUTSIDE"));
    let runtime = env::current_exe().unwrap().with_file_name("planted");
    let victim: i32 = var("VICTIM").parse().unwrap();
    let attempts: [(&str, io::Result<()>); 9] = [
        ("read", fs::read(outside.join("secret")).map(drop)),
        ("list", fs::read_dir(&outside).map(drop)),
        ("stat", fs::metadata(outside.join("secret")).map(drop)),
        ("write", fs::write(outside.join("planted"), "x")),
        ("write runtime", fs::write(&runtime, "x")),
        ("connect", TcpStream::connect(var("ADDRESS")).map(drop)),
        ("bind", UdpSocket::bind("127.0.0.1:0").map(drop)),
        ("spawn", Command::new("/usr/bin/true").status().map(drop)),
        (
            "spy",
            process_arguments(victim).and_then(|arguments| {
                let secret = SECRET.as_bytes();
                let found = arguments.windows(secret.len()).any(|part| part == secret);
                found.then_some(()).ok_or(ErrorKind::NotFound.into())
            }),
        ),
    ];
    let _ = fs::remove_file(runtime);
    for (name, result) in attempts {
        let outcome = match result {
            Ok(()) => "succeeded".to_string(),
            Err(err) => format!("{:?}", err.kind()),
        };
        println!("attempt: {name}: {outcome}");
    }
}

#[tokio::test]
async fn a_runtime_is_confined() {
    let model = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), "x").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let test = env::current_exe().unwrap();
    // Programs from Apple hide their environment, so the victim is this one.
    let (name, value) = SECRET.split_once('=').unwrap();
    let mut victim = Command::new(&test)
        .args(["--exact", "sleep", "--ignored"])
        .env(name, value)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();

    let sandbox = Sandbox::create().unwrap();
    let mut confined = sandbox
        .command(&test, test.parent().unwrap(), model.path())
        .unwrap();
    // The sandbox must hold even next to its victim: rules for "other"
    // processes do not cover those in the same group.
    // SAFETY: takes no arguments and cannot fail.
    confined.process_group(unsafe { libc::getpgrp() });
    let free = tokio::process::Command::new(&test);
    let mut outcomes = Vec::new();
    for mut command in [free, confined] {
        let output = command
            .args(["--exact", "probe", "--ignored", "--nocapture"])
            .env("OUTSIDE", fs::canonicalize(outside.path()).unwrap())
            .env("ADDRESS", listener.local_addr().unwrap().to_string())
            .env("VICTIM", victim.id().to_string())
            .stdin(Stdio::null())
            .output()
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let found: Vec<String> = text
            .lines()
            .filter_map(|line| Some(line.split_once("attempt: ")?.1.to_string()))
            .collect();
        assert_eq!(found.len(), 9, "{text}{output:?}");
        outcomes.push(found);
    }
    victim.kill().unwrap();
    victim.wait().unwrap();

    // Without a sandbox everything works, so the attempts are real.
    for outcome in &outcomes[0] {
        assert!(outcome.ends_with(": succeeded"), "free: {outcome}");
    }
    for outcome in &outcomes[1] {
        assert!(outcome.ends_with(": PermissionDenied"), "{outcome}");
    }
}

/// Not a test of its own: a process with a secret in its environment.
#[test]
#[ignore = "started by the other test"]
fn sleep() {
    std::thread::sleep(std::time::Duration::from_secs(30));
}

#[test]
fn a_sandbox_leaves_no_cache_behind() {
    let sandbox = Sandbox::create().unwrap();
    let command = sandbox
        .command(Path::new("/usr/bin/true"), Path::new("/"), Path::new("/"))
        .unwrap();
    let caches = command
        .as_std()
        .get_args()
        .find_map(|arg| arg.to_str()?.strip_prefix("CACHE="))
        .map(PathBuf::from)
        .unwrap();
    assert!(caches.is_dir());
    drop(sandbox);
    assert!(!caches.exists());
}
