//! After scripts/smoke.sh --gpu, use its model and 12 questions across two
//! Guilds. Read the artifact back from a local stand-in for Hugging Face.
mod home;
mod hub;
mod relay;
mod wire;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use hearth_client::Credentials;
use hearth_client::api::{LeaseRequest, PublicationClaim};
use hearth_client::auth::sha256_hex;
use hearth_daemon::{
    Broker, GuildConfig, MlxRuntime, PeerBroker, PublicationChecker, PublicationState, VllmRuntime,
};
use home::*;
use tokio::process::Command;
use tokio::time::timeout;

static GPU: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const DATA: &str = "30102584560001a8e140d3e68ca2f96ceda11e6156b5298b8a349c5e2e0ff9c5";

fn worker_settings(server: &wire::Server, data: &Path) -> String {
    let config = if cfg!(target_os = "macos") {
        include_str!("../../../examples/worker-mlx.toml")
    } else {
        include_str!("../../../examples/worker-cuda.toml")
    };
    config
        .replace("127.0.0.1:7717", &server.address.to_string())
        .replace("\"worker-data\"", &format!("\"{}\"", data.display()))
}

async fn work(server: &wire::Server, member: &Node, data: &Path) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("worker.toml");
    fs::write(&file, worker_settings(server, data)).unwrap();
    let credentials = Credentials {
        identity: member.identity.clone(),
        key: member.key.clone(),
    };
    credentials.create(&dir.path().join("worker.key")).unwrap();
    println!("Running the stock CLI worker for {}", member.id());
    let status = timeout(
        Duration::from_secs(900),
        Command::new(env!("CARGO_BIN_EXE_hearthd"))
            .args(["worker", "--drain", "--config"])
            .arg(&file)
            .kill_on_drop(true)
            .status(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(status.success());
}

fn job(name: &str, digest: &str) -> String {
    let manifest = include_str!("../../../examples/gsm-hard-small.hearth.toml")
        .replace(
            "name = \"gsm-hard-qwen-0.5b\"",
            &format!("name = \"{name}\""),
        )
        .replace("github:sodeyama", "github:alice")
        .replace(
            "datasets/sodeyama/gsm-hard-qwen-0.5b",
            "datasets/alice/results",
        )
        .replace("guild.tokyo-oss-lab.example", HOME)
        .replace(
            "2032b0188a49ac0ec38cbe1e695e7d62d6dddc44bbb64f920728aca710e9ddef",
            digest,
        )
        .replace("dataset_items = 1319", "dataset_items = 12")
        .replace("shard_size = 33", "shard_size = 12")
        .replace("max_tokens = 512", "max_tokens = 300")
        .replace("spot_check_rate = 0.1", "spot_check_rate = 1.0");
    manifest + "\npeers = true\n"
}

async fn wait_for_delivery(working: &Broker, home: &Home, expected: i64) {
    let db = rusqlite::Connection::open(working.config().data_dir.join("guild.db")).unwrap();
    for _ in 0..120 {
        let n: i64 = db
            .query_row("SELECT COUNT(*) FROM relay_queue", [], |r| r.get(0))
            .unwrap();
        if n == 0
            && home.read::<i64>(
                "SELECT COUNT(*) FROM leases WHERE worker_key IS NOT NULL AND receipt IS NOT NULL",
            ) == expected
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("the delivery did not arrive");
}

struct Pair {
    home: Home,
    config: GuildConfig,
    source: wire::Server,
    ready: LeaseRequest,
    data: std::path::PathBuf,
}

async fn pair() -> Pair {
    let data = std::path::PathBuf::from(std::env::var("HEARTH_WORKER_DATA").unwrap());
    let rows = fs::read(data.join("datasets").join(format!("{DATA}.jsonl"))).unwrap();
    assert_eq!(sha256_hex(&rows), DATA);
    assert_eq!(rows.iter().filter(|&&b| b == b'\n').count(), 12);
    let runtime = if cfg!(target_os = "macos") {
        MlxRuntime::reference()
    } else {
        VllmRuntime::reference()
    };
    let mut home = guild_with(0, |c| {
        c.approved_runtimes = vec![MlxRuntime::reference(), VllmRuntime::reference()];
        c.policy.lease_secs = 600;
        c.policy.check_publications = false;
    });
    let connected = relay::connect(&mut home).await;
    let peer = &connected.peers[0];
    let file = home.dir.path().join("working.toml");
    fs::write(
        &file,
        format!(
            r#"
domain = "{AWAY}"
data_dir = "working"
approved_runtimes = ["{runtime}"]
[policy]
lease_secs = 600
[[peers]]
domain = "{HOME}"
broker = "{}"
public_key = "{}"
primitives = ["rl.rollout"]
credit_limit_ncu = 0.4
"#,
            peer.broker.as_deref().unwrap(),
            peer.public_key
        ),
    )
    .unwrap();
    let config = GuildConfig::load(&file).unwrap();
    for c in [&home.config, &config] {
        let dir = c.data_dir.join("datasets");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{DATA}.jsonl")), &rows).unwrap();
    }
    let remote = &config.peers[0];
    let source = wire::Server {
        address: remote
            .broker
            .as_ref()
            .unwrap()
            .strip_prefix("http://")
            .unwrap()
            .parse()
            .unwrap(),
        key: remote.public_key.clone(),
    };
    let ready = LeaseRequest {
        runtimes: vec![runtime],
        vram_gb: 12,
        primitives: vec![],
    };
    Pair {
        home,
        config,
        source,
        ready,
        data,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs scripts/smoke.sh --gpu and HEARTH_WORKER_DATA"]
async fn two_guilds_write_score_and_check_publication() {
    let _guard = GPU.lock().await;
    let Pair {
        home,
        config,
        source,
        ready,
        data,
    } = pair().await;
    let hub = hub::Hub::default();
    let url = hub.start().await;
    let revision = "a".repeat(40);
    hub.put(
        &format!("/api/datasets/alice/results/revision/{revision}"),
        br#"{"private":false,"gated":false,"disabled":false,"cardData":{"license":"apache-2.0"}}"#,
    );
    hub.put(
        "/api/datasets/alice/results/commits/main",
        serde_json::json!([{"id":revision}]).to_string().as_bytes(),
    );
    let checks = PublicationChecker::with_hosts(&url, &url, &url).unwrap();
    let working = Arc::new(open(&config).with_publications(checks));
    let destination = relay::serve_member(working.clone()).await;
    let requester = source.member(&home.alice);
    let peer = PeerBroker::new(&config, HOME).unwrap();
    assert_eq!(peer.sync_account(&working).await.unwrap().number, 0);
    for i in 1..=2 {
        for m in &home.members {
            assert!(
                source
                    .member(m)
                    .request_lease(&ready)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let name = if i == 1 { "real-writer" } else { "real-score" };
        let job = requester.submit_job(job(name, DATA)).await.unwrap();
        println!("{} {}", name, job.job_id);
        let query = PeerBroker::new(&config, HOME).unwrap();
        let fetched = query.job(&job.job_id).await.unwrap();
        assert!(fetched.fits(&ready));
        assert_eq!(
            working
                .expected_answers(&fetched.manifest.workload)
                .await
                .unwrap()
                .len(),
            12
        );
        if i == 2 {
            work(&source, &home.members[2], &data).await;
        }
        work(&destination, &bob(), &data).await;
        wait_for_delivery(&working, &home, i).await;
        assert_eq!(working.peer_status(HOME).unwrap().working, 1);
        let state = working.peer_credit(HOME).unwrap();
        assert_eq!(state.held_ncu, 0.);
        assert_eq!(state.delivered_ncu, 0.2 * i as f64);
        for m in &home.members[..if i == 1 { 2 } else { 1 }] {
            work(&source, m, &data).await;
        }
        home.broker.tick(Utc::now()).unwrap();
        let result = requester.job(&job.job_id).await.unwrap();
        assert_eq!(
            (
                result.shards.verified,
                result.shards.audited,
                result.shards.failed
            ),
            (1, 1, 0)
        );
        let proof = PeerBroker::new(&config, HOME).unwrap();
        for b in [&working, &Arc::new(open(&config))] {
            let page = proof.sync_account(b).await.unwrap();
            assert_eq!(page.number, i as u64);
            assert_eq!(page.total_ncu, 0.2 * i as f64);
            let status = b.peer_status(HOME).unwrap();
            assert_eq!(status.working, 0);
            assert_eq!(status.earnings, [(bob().id(), 0.2 * i as f64)]);
        }
        let copy = rusqlite::Connection::open(config.data_dir.join("guild.db")).unwrap();
        let (digest, score): (String, bool) = copy
            .query_row(
                "SELECT output_sha256, json_extract(lease, '$.output_to_score') IS NOT NULL
             FROM relays WHERE json_extract(lease, '$.job_id') = ?1",
                [&job.job_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(score, i == 2);
        let generated = requester
            .artifact(&job.job_id)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(sha256_hex(&generated), digest);
        assert_eq!(
            generated,
            fs::read(config.data_dir.join("outputs").join(&digest)).unwrap()
        );
        let lines = generated.iter().filter(|&&b| b == b'\n').count();
        assert_eq!(lines, 48);
        let path = format!("{name}.jsonl");
        hub.put(
            &format!("/datasets/alice/results/resolve/{revision}/{path}"),
            &generated,
        );
        let claim = PublicationClaim {
            sha256: digest.clone(),
            revision: revision.clone(),
            path,
        };
        requester
            .claim_publication(&job.job_id, &claim)
            .await
            .unwrap();
        working
            .refresh_peer_publication(HOME, &job.job_id, Utc::now())
            .await
            .unwrap();
        working
            .check_peer_publication(HOME, &job.job_id, Utc::now())
            .await
            .unwrap();
        let saved = open(&config).peer_report(HOME, &job.job_id).unwrap();
        assert_eq!(
            saved.job.state,
            PublicationState::Confirmed,
            "{:?}",
            saved.job.problem
        );
        assert_eq!(saved.parts.len(), 1);
        assert_eq!(saved.parts[0].sha256, digest);
        assert_eq!(saved.parts[0].size, generated.len() as u64);
        println!(
            "{} verified, audited and checked on the local host, {} lines, both copies {}, paid {:.2} NCU after sync and reopen",
            name,
            lines,
            digest,
            0.2 * i as f64
        );
    }
}

async fn fixed_score(server: &wire::Server, member: &Node, ready: &LeaseRequest) {
    let client = server.member(member);
    let lease = client.request_lease(ready).await.unwrap().unwrap();
    let bytes = client.output_to_score(&lease.lease_id).await.unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert_eq!(text.lines().count(), 132);
    assert_eq!(lease.completions_to_score.len(), 128);
    let mut score = receipt(member, &lease, text, &[1000.0; 128]);
    let passed = text
        .lines()
        .filter(|s| serde_json::from_str::<serde_json::Value>(s).unwrap()["passed"] == true)
        .count();
    score
        .metrics
        .insert(hearth_core::PASS_RATE.to_string(), passed as f64 / 132.);
    client
        .submit_receipt(&score.signed(&member.key))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs scripts/smoke.sh --gpu and HEARTH_WORKER_DATA"]
async fn two_guilds_check_both_kinds_of_refutation() {
    let _guard = GPU.lock().await;
    for scoring in [true, false] {
        let Pair {
            home,
            config,
            source,
            ready,
            data,
        } = pair().await;
        let working = Arc::new(open(&config));
        let destination = relay::serve_member(working.clone()).await;
        for m in &home.members {
            assert!(
                source
                    .member(m)
                    .request_lease(&ready)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let manifest = job("review", DATA)
            .replace("rollouts_per_prompt = 4", "rollouts_per_prompt = 11")
            .replace("max_tokens = 300", "max_tokens = 96");
        source
            .member(&home.alice)
            .submit_job(manifest)
            .await
            .unwrap();

        if scoring {
            work(&source, &home.members[2], &data).await;
            fixed_score(&destination, &bob(), &ready).await;
        } else {
            work(&destination, &bob(), &data).await;
        }
        wait_for_delivery(&working, &home, 1).await;
        for member in &home.members[..2] {
            if scoring {
                work(&source, member, &data).await;
            } else {
                fixed_score(&source, member, &ready).await;
            }
        }
        let peer = PeerBroker::new(&config, HOME).unwrap();
        peer.sync_account(&working).await.unwrap();
        let entry = working.received_entry(HOME, 1).unwrap();
        let account = working.received_account(HOME).unwrap();
        let credit = working.peer_credit(HOME).unwrap();
        assert!(matches!(
            entry.outcome,
            hearth_core::LeaseOutcome::Refuted { .. }
        ));
        let root = home.dir.path();
        fs::write(
            root.join("worker.toml"),
            worker_settings(&destination, &data),
        )
        .unwrap();
        assert!(!root.join("worker.key").exists());
        let result = timeout(
            Duration::from_secs(900),
            Command::new(env!("CARGO_BIN_EXE_hearthd"))
                .current_dir(root)
                .args([
                    "peer",
                    "check",
                    &entry.lease_id,
                    "--config",
                    "working.toml",
                    "--worker",
                    "worker.toml",
                ])
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        let out = String::from_utf8(result.stdout).unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        for line in out.lines().filter(|s| {
            s.starts_with("peer=")
                || s.starts_with("Checking ")
                || s.starts_with("evidence ")
                || s.starts_with("receipts_")
        }) {
            println!("{line}");
        }
        assert!(
            out.contains(&format!(
                "receipts_support_refutation=true local_refutation={scoring} confirmed={scoring}"
            )),
            "{out}\n{err}"
        );
        assert_eq!(result.status.success(), scoring);
        assert!(out.contains("Checking 128 named completions out of 132."));
        assert_eq!(out.matches("place=").count(), 128);
        assert_eq!(out.matches("  deciding ").count(), 256);
        assert_eq!(
            out.matches("  submitted ").count(),
            if scoring { 128 } else { 0 }
        );
        if !scoring {
            assert!(err.contains("did not confirm"), "{err}");
        }
        let reopened = open(&config);
        assert_eq!(reopened.received_entry(HOME, 1).unwrap(), entry);
        assert_eq!(reopened.received_account(HOME).unwrap(), account);
        assert_eq!(reopened.peer_credit(HOME).unwrap(), credit);
    }
}
