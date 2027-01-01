use super::*;
use hearth_cli::setup::{enrollment, reporting, store};
use hearth_client::{control::OwnerClient, device::Command as Control, managed::Host};
use std::fs;

#[path = "enroll/probe.rs"]
mod probe;

fn save(db: &Store, name: &str, profile: Profile) {
    profile.validate().unwrap();
    db.conn
        .execute(
            "INSERT INTO revisions(name,revision,body) VALUES(?1,1,?2)",
            rusqlite::params![name, store::encode(&profile).unwrap()],
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_worker_proof_owner_confirmation_and_registration_do_not_grant_intake() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path();
    let worker = tempfile::tempdir().unwrap();
    let root = worker.path();
    let operator = tempfile::tempdir().unwrap();
    let local = operator.path();
    let mut db = Store::open(&root.join("profiles-v1"), true).unwrap();
    let ops = Store::open(&local.join("profiles-v1"), true).unwrap();
    let mut cfg: GuildConfig =
        toml::from_str("domain='home.example'\ndata_dir='.'\napproved_runtimes=[]").unwrap();
    cfg.data_dir = local.join("guild");
    let pin = create_missing_broker_key(&cfg.data_dir)
        .unwrap()
        .public_key();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");
    let member = profile(dir, &pin, &url);
    let b = Broker::open(cfg.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    b.add_member(member.identity.clone(), chrono::Utc::now())
        .unwrap();
    let b = Arc::new(b);
    let client = OwnerClient::new(&url, &pin, member).unwrap();
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(b.clone(), listener, async {
        let _ = done.await;
    }));
    save(
        &ops,
        "control",
        Profile {
            roles: [Role::Controller].into(),
            settings: [
                ("controller.domain".into(), json!(cfg.domain)),
                ("controller.data_dir".into(), json!(cfg.data_dir)),
                ("controller.device_control".into(), json!(true)),
            ]
            .into(),
        },
    );
    save(&db, "worker", probe::worker(&url));
    let owner = "github:alice@home.example";
    let p = enrollment::prepare(
        &mut db,
        "worker",
        enrollment::Intent {
            owner,
            broker_key: &pin,
            replacement: None,
            renew: None,
        },
        chrono::Utc::now().timestamp() - 1,
    )
    .unwrap();
    {
        use std::io::{Seek, Write};
        let mut ordinary = tempfile::tempfile().unwrap();
        ordinary.write_all("af".repeat(32).as_bytes()).unwrap();
        ordinary.rewind().unwrap();
        let output = command(root, &["managed", "execution-public", "--json"])
            .stdin(ordinary)
            .output()
            .unwrap();
        assert!(!output.status.success());
    }
    let public = ok(with_input(
        command(root, &["managed", "execution-public", "--json"]),
        &seed(3).to_secret_hex(),
    ));
    assert_eq!(public["execution_public_key"], seed(3).public_key());
    let host = json!({"owner":{"guild":{"domain":cfg.domain,"key":pin},"member":owner,"key":seed(2).public_key()},
        "device":{"target":p.target,"pairing":p.fingerprint(),"execution":seed(3).public_key()},
        "enforcer":seed(4).public_key(),"pool":"59".repeat(32),"instance":"26".repeat(16)});
    let verified: Host = serde_json::from_value(host.clone()).unwrap();
    assert!(verified.valid());
    let mut other = host.clone();
    other["pool"] = json!("29".repeat(32));
    for d in [dir, root, local] {
        hearth_client::document::create(&d.join("pin"), &host).unwrap();
        hearth_client::document::create(&d.join("other"), &other).unwrap();
    }
    let prove = |rev: &str, key: u8| {
        let output = with_input(
            command(
                root,
                &[
                    "managed",
                    "bind-worker",
                    "--profile",
                    "worker",
                    "--revision",
                    rev,
                    "--pin",
                    "pin",
                    "--out",
                    "request",
                    "--json",
                ],
            ),
            &seed(key).to_secret_hex(),
        );
        assert!(!String::from_utf8_lossy(&output.stdout).contains(&seed(key).to_secret_hex()));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(&seed(key).to_secret_hex()));
        output
    };
    assert!(!prove("2", 3).status.success());
    client
        .send(Control::Confirm {
            pairing: Box::new(p.clone()),
        })
        .await
        .unwrap();
    let reported = reporting::sync(&mut db, "worker").await.unwrap();
    assert_eq!(reported.state, "confirmed");
    assert!(!prove("2", 3).status.success());
    assert!(!prove("3", 2).status.success());
    let first = ok(prove("3", 3));
    assert_eq!(first["intake"], false);
    assert!(!prove("3", 3).status.success());
    let raw = fs::read_to_string(root.join("request")).unwrap();
    assert!(!raw.contains(&seed(3).to_secret_hex()));
    fs::copy(root.join("request"), dir.join("request")).unwrap();
    let review = |file: &str, confirm: Option<&str>| {
        let mut cmd = command(
            dir,
            &[
                "managed",
                "review-binding",
                "--profile",
                "desk",
                "--request",
                "request",
                "--pin",
                file,
                "--json",
            ],
        );
        if let Some(id) = confirm {
            cmd.args(["--confirm", id, "--out", "signed"]);
        }
        cmd.output().unwrap()
    };
    use std::os::unix::fs::PermissionsExt;
    let incoming = dir.join("request");
    fs::set_permissions(&incoming, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!review("pin", None).status.success());
    fs::set_permissions(&incoming, fs::Permissions::from_mode(0o600)).unwrap();
    let preview = ok(review("pin", None));
    assert_eq!(preview["binding"], first["binding"]);
    assert_eq!(preview["approved"], false);
    let reference = preview["binding"].as_str().unwrap();
    assert!(!review("other", Some(reference)).status.success());
    assert!(!review("pin", Some(&"ff".repeat(32))).status.success());
    assert!(!dir.join("signed").exists());
    let approved = ok(review("pin", Some(reference)));
    assert_eq!(approved["approved"], true);
    assert_eq!(approved["intake"], false);
    fs::copy(dir.join("signed"), local.join("signed")).unwrap();
    let register = |file: &str, expected: &str, rev: &str| {
        command(
            local,
            &[
                "managed",
                "register-binding",
                "--profile",
                "control",
                "--revision",
                rev,
                "--pin",
                file,
                "--registration",
                "signed",
                "--confirm",
                expected,
                "--json",
            ],
        )
        .output()
        .unwrap()
    };
    for (pin, confirm, rev) in [
        ("other", reference, "1"),
        ("pin", reference, "2"),
        ("pin", "other", "1"),
    ] {
        assert!(!register(pin, confirm, rev).status.success());
    }
    let listing = || {
        ok(command(
            dir,
            &["managed", "inventory", "--profile", "desk", "--json"],
        )
        .output()
        .unwrap())
    };
    assert_eq!(listing()["targets"], json!([]));
    probe::conditions(&mut db, &client, &verified, &dir.join("signed"), &b, None).await;
    let installed = ok(register("pin", reference, "1"));
    probe::conditions(
        &mut db,
        &client,
        &verified,
        &dir.join("signed"),
        &b,
        Some(installed["registered_at_ms"].as_i64().unwrap()),
    )
    .await;
    assert_eq!(installed["created"], true);
    assert_eq!(installed["intake"], false);
    let view = listing();
    assert_eq!(view["targets"].as_array().unwrap().len(), 1);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop(b);
    let recovered = ok(register("pin", reference, "1"));
    assert_eq!(recovered["created"], false);
    assert_eq!(recovered["registered_at_ms"], installed["registered_at_ms"]);
    let ctrl = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let listener = TcpListener::bind(addr).await.unwrap();
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(Arc::new(ctrl), listener, async {
        let _ = done.await;
    }));
    assert_eq!(listing()["targets"], view["targets"]);
    client
        .send(Control::Revoke { target: p.target })
        .await
        .unwrap();
    assert_eq!(listing()["targets"], json!([]));
    assert!(!register("pin", reference, "1").status.success());
    assert!(!review("pin", None).status.success());
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
