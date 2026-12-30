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

#[path = "managed_agent/enroll.rs"]
mod enroll;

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

#[track_caller]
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

fn with_input(mut cmd: Command, input: &str) -> Output {
    use std::{io::Write, process::Stdio};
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
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn propose(dir: &Path) -> Value {
    let pin = seed(1).public_key();
    let member = profile(dir, &pin, "http://127.0.0.1:1");
    let device = "ca".repeat(16);
    let inventory = json!({
        "version":1,"observed_at_ms":chrono::Utc::now().timestamp_millis(),"salt":"ab".repeat(16),
        "owner":{"member":member.identity.canonical_id(),"key":member.key.public_key(),
            "guild":{"key":pin,"domain":"home.example"}},
        "devices":[{"target":{"id":device,"generation":4},"pairing":"af".repeat(32),
            "execution":seed(4).public_key()}]
    });
    std::fs::write(dir.join("inventory"), inventory.to_string()).unwrap();
    let export = || {
        command(
            dir,
            &[
                "managed",
                "handoff-draft",
                "job.toml",
                "--profile",
                "desk",
                "--inventory",
                "inventory",
                "--inbox",
                "inbox",
                "--out",
                "view",
                "--json",
                "--device",
            ],
        )
    };
    assert!(
        !export()
            .arg("be".repeat(16))
            .output()
            .unwrap()
            .status
            .success()
    );
    let v = ok(export().arg(&device).output().unwrap());
    assert!(!export().arg(&device).output().unwrap().status.success());
    assert_eq!(
        std::fs::read_dir(dir.join("inbox/managed-v1"))
            .unwrap()
            .count(),
        1
    );
    let raw = std::fs::read_to_string(dir.join("view")).unwrap();
    for private in [
        &pin,
        &device,
        "Qwen",
        "home.example",
        "github:alice",
        "hf://",
        "desk",
        "job.toml",
        "127.0.0.1",
        "seal",
    ] {
        assert!(!raw.contains(private));
    }
    v
}

fn project(dir: &Path, op: Value) -> Value {
    ok(with_input(
        command(dir, &["agent", "--summary", "view", "--json"]),
        &op.to_string(),
    ))
}

#[test]
fn the_cli_and_mcp_grant_one_repeatable_proposal_without_access_to_the_inbox() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let owner = propose(dir);
    let capabilities = project(dir, json!({"op":"hearth_capabilities"}));
    let t = &capabilities["template"];
    let op = json!({"op":"hearth_prepare","template":t});
    let result = project(dir, op.clone());
    assert_eq!(result["draft_id"], owner["draft_id"]);
    assert_eq!(result["generation_rollouts"], 48);
    assert_eq!(result["shards"], 4);
    assert_eq!(
        result["estimated_ncu"],
        owner["preview"]["quote"]["estimated_ncu"]
    );
    for field in ["submitted", "reserved", "managed_submission"] {
        assert_eq!(result[field], false);
    }
    for field in ["duration_seconds", "budget_ncu", "bond_ncu"] {
        assert!(result[field].is_null());
    }
    assert_eq!(result, project(dir, op));
    assert_eq!(
        result,
        project(
            dir,
            json!({"op":"hearth_get_draft","draft_id":result["draft_id"]})
        )
    );
    let requests = [
        ("hearth_prepare", json!({"template":t})),
        ("hearth_get_draft", json!({"draft_id":result["draft_id"]})),
        ("hearth_prepare", json!({"template":t,"device":"other"})),
        ("hearth_prepare", json!({"template":"00".repeat(16)})),
        ("hearth_approve", json!({})),
    ];
    let mut stdin = String::new();
    for (id, (name, arguments)) in requests.iter().enumerate() {
        stdin.push_str(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":arguments,"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
                "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"},"io.modelcontextprotocol/clientCapabilities":{}}}}).to_string());
        stdin.push('\n');
    }
    let out = with_input(command(dir, &["mcp", "--summary", "view"]), &stdin);
    assert!(out.status.success());
    let rows: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|x| serde_json::from_str(x).unwrap())
        .collect();
    assert_eq!(rows.len(), 5);
    for i in &rows[..2] {
        assert_eq!(i["result"]["structuredContent"], result);
    }
    for i in &rows[2..] {
        assert!(i.get("error").is_some() || i["result"]["isError"] == true);
    }
    assert_eq!(
        std::fs::read_dir(dir.join("inbox/managed-v1"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn interrupted_exports_recover_the_same_original_without_widening_selection() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let owner = propose(dir);
    let id = owner["draft_id"].as_str().unwrap();
    let path = dir.join(format!("inbox/managed-v1/managed-{id}.json"));
    let original = std::fs::read(&path).unwrap();
    let export = |inbox: &str, out: &str| {
        command(
            dir,
            &[
                "managed",
                "handoff-draft",
                "job.toml",
                "--profile",
                "desk",
                "--inventory",
                "inventory",
                "--inbox",
                inbox,
                "--out",
                out,
                "--json",
                "--device",
                &"ca".repeat(16),
            ],
        )
        .output()
        .unwrap()
    };
    assert!(!export("inbox", "missing/subdir").status.success());
    assert!(!export("other", "moved").status.success());
    assert!(!dir.join("moved").exists());
    std::fs::rename(&path, dir.join("reserved")).unwrap();
    let retry = ok(export("inbox", "retry"));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(retry["draft_id"], owner["draft_id"]);
    assert_eq!(retry["expires_at"], owner["expires_at"]);
    let read = |file| {
        ok(
            command(dir, &["agent", "--brief", "--summary", file, "--json"])
                .output()
                .unwrap(),
        )
    };
    assert_eq!(read("view"), read("retry"));
    std::fs::write(dir.join("job.toml"), format!("{TEMPLATE}\n")).unwrap();
    assert!(!export("inbox", "changed").status.success());
    assert!(!dir.join("changed").exists());
    assert_eq!(
        std::fs::read_dir(dir.join("inbox/managed-v1"))
            .unwrap()
            .count(),
        1
    );
    let db = Store::open(&dir.join("profiles-v1"), false).unwrap();
    let n: i64 = db
        .conn
        .query_row("SELECT count(*) FROM managed_proposals", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn only_the_original_private_file_can_open_the_review_and_copies_never_approve() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let owner = propose(dir);
    let id = owner["draft_id"].as_str().unwrap();
    let open = || {
        command(
            dir,
            &[
                "tui",
                "--managed-review",
                id,
                "--inbox",
                "inbox",
                "--profile",
                "desk",
                "--once",
            ],
        )
    };
    let first = open().output().unwrap();
    assert!(first.status.success(), "{first:?}");
    let output = String::from_utf8(first.stdout).unwrap();
    for detail in [
        "Owner review pending",
        "Submission disabled",
        "generation 4",
        "Apache-2.0",
        "hf://datasets/",
        "Provider",
        "Run time unknown",
    ] {
        assert!(
            output.to_lowercase().contains(&detail.to_lowercase()),
            "{detail}"
        );
    }
    for arg in ["--devices", "--services", "--network"] {
        assert!(!open().arg(arg).output().unwrap().status.success());
    }
    let path = dir.join(format!("inbox/managed-v1/managed-{id}.json"));
    let raw = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, raw.replace("Qwen2.5", "Qwen3.5")).unwrap();
    assert!(!open().output().unwrap().status.success());
    std::fs::write(&path, &raw).unwrap();
    let db = Store::open(&dir.join("profiles-v1"), false).unwrap();
    db.conn
        .execute(
            "UPDATE managed_proposals SET rejected=1 WHERE draft=?1",
            [id],
        )
        .unwrap();
    for _ in 0..2 {
        let view = open().output().unwrap();
        assert!(view.status.success());
        assert!(String::from_utf8(view.stdout).unwrap().contains("Rejected"));
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
    assert_eq!(
        std::fs::read_dir(dir.join("inbox/managed-v1"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
#[ignore = "interactive review uses Python 3 and a pseudo-terminal"]
fn a_terminal_can_decline_a_test_proposal_but_enter_does_not_start_work() {
    let dir = tempfile::tempdir().unwrap();
    let v = propose(dir.path());
    let id = v["draft_id"].as_str().unwrap();
    let outcome = Command::new("python3")
        .args([
            "-B",
            "-S",
            "-c",
            include_str!("managed_agent/review.py"),
            env!("CARGO_BIN_EXE_hearth"),
            id,
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(outcome.status.success(), "{outcome:?}");
    for _ in 0..2 {
        let observed = command(
            dir.path(),
            &[
                "tui",
                "--managed-review",
                id,
                "--profile",
                "desk",
                "--inbox",
                "inbox",
                "--once",
            ],
        )
        .output()
        .unwrap();
        assert!(observed.status.success());
        assert!(
            String::from_utf8(observed.stdout)
                .unwrap()
                .contains("Rejected")
        );
    }
    let retry = command(
        dir.path(),
        &[
            "managed",
            "handoff-draft",
            "job.toml",
            "--profile",
            "desk",
            "--inventory",
            "inventory",
            "--inbox",
            "inbox",
            "--out",
            "retry",
            "--json",
            "--device",
            &"ca".repeat(16),
        ],
    )
    .output()
    .unwrap();
    assert!(!retry.status.success());
    assert!(!dir.path().join("retry").exists());
    let snapshot = project(dir.path(), json!({"op":"hearth_get_draft","draft_id":id}));
    assert_eq!(snapshot["submitted"], false);
    assert_eq!(snapshot["live"], false);
}

#[test]
fn an_already_expired_proposal_stays_closed_with_time_left_on_the_clock() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let owner = propose(root);
    let id = owner["draft_id"].as_str().unwrap();
    let open = || {
        let v = command(
            root,
            &[
                "tui",
                "--managed-review",
                id,
                "--inbox",
                "inbox",
                "--profile",
                "desk",
                "--once",
            ],
        )
        .output()
        .unwrap();
        assert!(v.status.success(), "{v:?}");
        String::from_utf8(v.stdout).unwrap()
    };
    assert!(open().contains("Owner review pending"));
    let db = Store::open(&root.join("profiles-v1"), false).unwrap();
    db.conn
        .execute(
            "INSERT INTO managed_proposal_expiry(draft) VALUES(?1)",
            [id],
        )
        .unwrap();
    drop(db);
    for _ in 0..2 {
        let text = open();
        assert!(
            text.contains("Expired")
                && text.contains("Submission disabled")
                && !text.contains("Owner review pending")
        );
    }
    let out = command(
        root,
        &[
            "managed",
            "handoff-draft",
            "job.toml",
            "--profile",
            "desk",
            "--inventory",
            "inventory",
            "--inbox",
            "inbox",
            "--out",
            "new-view",
            "--device",
            &"ca".repeat(16),
        ],
    )
    .output()
    .unwrap();
    assert!(!out.status.success() && !root.join("new-view").exists());
}
