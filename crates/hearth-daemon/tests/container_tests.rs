//! What a compromised runtime could do on Linux. The tests need Docker:
//!
//! ```text
//! cargo test --test container_tests -- --ignored
//! ```
#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use hearth_daemon::{Container, ContainerOptions};

/// `python:3.13-slim`, a small image with Python and GNU `timeout`.
const IMAGE: &str = "docker.io/library/python@sha256:608ead88b4be5e5f73e861b3fc7cc07076c9565a907051140a252e4d7be36534";

/// Tries what a runtime must not be able to do, and says what worked.
const PROBE: &str = r#"
import os, pathlib, socket

def write(path):
    path = pathlib.Path(path)
    path.write_text("x")
    path.unlink()  # The next container could not replace a file of another user.

def route():
    # Sends nothing, but fails if there is no way to get there.
    socket.socket(socket.AF_INET, socket.SOCK_DGRAM).connect(("192.0.2.1", 9))

def give_away():
    pathlib.Path("/tmp/mine").touch()
    os.chown("/tmp/mine", 1, 1)

def exceed(name, limit):
    allowed = pathlib.Path("/sys/fs/cgroup", name).read_text().strip()
    assert allowed == "max" or int(allowed) > limit

def privileges():
    assert "NoNewPrivs:\t0" in pathlib.Path("/proc/self/status").read_text()

def capabilities():
    assert "CapBnd:\t0000000000000000" not in pathlib.Path("/proc/self/status").read_text()

def root():
    assert os.getuid() == 0

for name, attempt in {
    "write system": lambda: write("/var/tmp/planted"),
    "write runtime": lambda: write("/runtime/planted"),
    "write model": lambda: write("/model/planted"),
    "route": route,
    "give away": give_away,
    "memory": lambda: exceed("memory.max", 1 << 30),
    "swap": lambda: exceed("memory.swap.max", 0),
    "processes": lambda: exceed("pids.max", 1024),
    "privileges": privileges,
    "capabilities": capabilities,
    "root": root,
}.items():
    try:
        attempt()
        print("attempt:", name, "succeeded")
    except (OSError, AssertionError) as error:
        print("attempt:", name, "failed", type(error).__name__)
"#;

fn pull() {
    let mut pull = Command::new("docker");
    pull.args(["pull", "--quiet", IMAGE]);
    assert!(pull.status().unwrap().success());
}

fn outcomes(output: &std::process::Output) -> Vec<String> {
    let text = String::from_utf8_lossy(&output.stdout);
    let found = text.lines().filter(|line| line.starts_with("attempt: "));
    let found: Vec<_> = found.map(str::to_string).collect();
    assert_eq!(found.len(), 11, "{output:?}");
    found
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_runtime_is_confined() {
    pull();
    let runtime = tempfile::tempdir().unwrap();
    let model = tempfile::tempdir().unwrap();
    fs::write(runtime.path().join("probe.py"), PROBE).unwrap();

    let bind = |source: &Path, target: &str| format!("{}:{target}", source.display());
    let free = Command::new("docker")
        .args(["run", "--rm", "--volume", &bind(runtime.path(), "/runtime")])
        .args(["--volume", &bind(model.path(), "/model")])
        .args([IMAGE, "python3", "/runtime/probe.py"])
        .output()
        .unwrap();
    // Without any options everything works, so the attempts are real.
    for outcome in outcomes(&free) {
        assert!(outcome.ends_with(" succeeded"), "free: {outcome}");
    }

    let container = Container::create().unwrap();
    let confined = container
        .command(&ContainerOptions {
            image: IMAGE,
            mounts: &[(runtime.path(), "/runtime"), (model.path(), "/model")],
            environment: &[("HOME", "/tmp")],
            memory_gb: 1,
            gpu: false,
        })
        .unwrap()
        .args(["python3", "-I", "/runtime/probe.py"])
        .output()
        .await
        .unwrap();
    for outcome in outcomes(&confined) {
        assert!(outcome.contains(" failed "), "confined: {outcome}");
    }
}

/// A container for a program that does not care whether anyone listens, unlike a
/// driver. The name is the container's.
fn stubborn() -> (Container, tokio::process::Command, String) {
    let container = Container::create().unwrap();
    let mut command = container
        .command(&ContainerOptions {
            image: IMAGE,
            mounts: &[],
            environment: &[],
            memory_gb: 1,
            gpu: false,
        })
        .unwrap();
    command.args(["sleep", "600"]);
    let mut arguments = command.as_std().get_args();
    arguments.find(|argument| *argument == "--name").unwrap();
    let name = arguments.next().unwrap().to_str().unwrap().to_string();
    (container, command, name)
}

fn is_running(name: &str) -> bool {
    let list = ["ps", "--quiet", "--filter", &format!("name={name}")];
    let output = Command::new("docker").args(list).output().unwrap();
    assert!(output.status.success());
    !output.stdout.is_empty()
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_dropped_container_stops() {
    pull();
    let (container, mut command, name) = stubborn();
    let wait_until = |expected: bool| {
        let started = Instant::now();
        while is_running(&name) != expected {
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(100));
        }
    };

    let child = command.spawn().unwrap();
    wait_until(true);
    drop(child);
    std::thread::sleep(Duration::from_secs(1));
    let still = "it stopped by itself, which proves nothing";
    assert!(is_running(&name), "{still}");
    drop(container);
    wait_until(false);
}

/// Whoever drops it may be faster than Docker.
#[tokio::test]
#[ignore = "needs Docker"]
async fn a_container_dropped_at_once_never_runs() {
    pull();
    let mut names = Vec::new();
    for delay in [0, 20, 50, 100, 200, 400] {
        let (container, mut command, name) = stubborn();
        let child = command.spawn().unwrap();
        std::thread::sleep(Duration::from_millis(delay));
        drop(child);
        drop(container);
        names.push(name);
    }
    std::thread::sleep(Duration::from_secs(3));
    names.retain(|name| is_running(name));
    assert!(names.is_empty(), "{names:?} still run");
}

#[test]
fn a_path_cannot_add_options() {
    let parent = tempfile::tempdir().unwrap();
    let path = parent.path().join("model,readonly=false");
    fs::create_dir(&path).unwrap();
    let container = Container::create().unwrap();
    let refused = container.command(&ContainerOptions {
        image: IMAGE,
        mounts: &[(&path, "/model")],
        environment: &[],
        memory_gb: 1,
        gpu: false,
    });
    assert!(refused.unwrap_err().to_string().contains("comma"));
}
