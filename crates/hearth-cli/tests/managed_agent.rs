#![cfg(any(target_os = "macos", target_os = "linux"))]

use hearth_cli::setup::{schema::Role, settings::Profile, store::Store};
use hearth_client::Credentials;
use hearth_core::SecretKey;
use hearth_daemon::{Broker, GuildConfig, create_missing_broker_key, serve};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Output},
    sync::Arc,
};
use tokio::net::TcpListener;

const TEMPLATE: &str = include_str!("../../hearth-client/src/managed/tests/gpu.toml");

fn seed(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hearth"));
    cmd.current_dir(dir)
        .env_clear()
        .env("HEARTH_HOME", dir)
        .args(args);
    cmd
}

fn ok(out: Output) -> Value {
    assert!(out.status.success(), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["ok"], true);
    value
}

fn profile(dir: &Path, pin: &str, url: &str) -> Credentials {
    let credentials = Credentials::new("github:alice", "home.example", seed(2));
    let identity = dir.join("owner");
    credentials.create(&identity).unwrap();
    let p = Profile {
        roles: [Role::Console].into(),
        settings: [
            ("console.broker".into(), json!(url)),
            ("console.broker_key".into(), json!(pin)),
            ("console.identity".into(), json!(identity)),
        ]
        .into(),
    };
    let store = Store::open(&dir.join("profiles-v1"), true).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO revisions(name,revision,body) VALUES('desk',1,?1)",
            [serde_json::to_string(&p).unwrap()],
        )
        .unwrap();
    std::fs::write(
        dir.join("job.toml"),
        TEMPLATE.replace(&seed(1).public_key(), pin),
    )
    .unwrap();
    credentials
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_and_a_verified_empty_choice_are_distinct_on_the_real_cli() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mut cfg: GuildConfig =
        toml::from_str("domain='home.example'\ndata_dir='.'\napproved_runtimes=[]").unwrap();
    cfg.data_dir = dir.join("home");
    let pin = create_missing_broker_key(&cfg.data_dir)
        .unwrap()
        .public_key();
    let credentials = profile(dir, &pin, &url);
    let b = Broker::open(cfg).unwrap().with_device_control().unwrap();
    b.add_member(credentials.identity, chrono::Utc::now())
        .unwrap();
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(Arc::new(b), listener, async {
        let _ = done.await;
    }));
    ok(command(
        dir,
        &[
            "managed",
            "inventory",
            "--profile",
            "desk",
            "--out",
            "inventory",
            "--json",
        ],
    )
    .output()
    .unwrap());
    let read = || {
        command(
            dir,
            &[
                "managed",
                "handoff-capacity",
                "job.toml",
                "--profile",
                "desk",
                "--inventory",
                "inventory",
                "--out",
                "counts",
                "--json",
            ],
        )
    };
    for extra in [
        vec![],
        vec!["--device", "bad"],
        vec!["--empty", "--device", "bad"],
    ] {
        assert!(!read().args(extra).output().unwrap().status.success());
        assert!(!dir.join("counts").exists());
    }
    let owner = ok(read().arg("--empty").output().unwrap());
    assert_eq!(owner["targets"], json!([]));
    let reader = ok(
        command(dir, &["agent", "--summary", "counts", "--brief", "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(reader["capacity"]["selected"], 0);
    assert_eq!(reader["next_action"], "select_devices");
    assert_eq!(reader["confirmed_free_slots"], 0);
    let text = std::fs::read_to_string(dir.join("counts")).unwrap();
    for forbidden in [&pin, &url, "alice", "home.example", "desk", "Qwen"] {
        assert!(!text.contains(forbidden));
    }
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    std::fs::rename(dir.join("counts"), dir.join("history")).unwrap();
    assert!(!read().arg("--empty").output().unwrap().status.success());
    assert!(!dir.join("counts").exists());
}
