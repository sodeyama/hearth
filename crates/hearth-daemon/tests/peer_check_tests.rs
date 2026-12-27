//! The working Guild can check a verdict without asking the peer again.
mod home;
mod relay;
mod wire;

use std::sync::Arc;

use chrono::Utc;
use hearth_client::api::Lease;
use hearth_client::auth::sha256_hex;
use hearth_core::{Score, ShardOutput};
use hearth_daemon::{Broker, PeerBroker, PeerCheck, Runner, Running, ShardScores};
use home::*;

struct Model([f64; 4]);

impl Runner for Model {
    fn run<'a>(&'a self, _: &'a Lease) -> Running<'a, ShardOutput> {
        panic!("a check must not generate text")
    }

    fn score<'a>(&'a self, lease: &'a Lease, bytes: &'a [u8]) -> Running<'a, ShardScores> {
        assert_eq!(bytes, text(0, "text ").as_bytes());
        assert_eq!(lease.output_to_score, Some(sha256_hex(bytes)));
        assert_eq!(lease.completions_to_score, [0, 1, 2, 3]);
        assert_eq!(lease.runtime, CUDA);
        Box::pin(async move {
            Ok(ShardScores {
                scores: self.0.map(|n| Score::from([n, 0.0])).to_vec(),
                metrics: Default::default(),
            })
        })
    }
}

async fn deliver(home: &mut Home, scoring: bool) -> (Arc<Broker>, Lease) {
    let config = relay::connect(home).await;
    let working = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
    home.stay_awake(Utc::now());
    home.submit(&manifest("review", 1));
    let output = text(0, "text ");
    if scoring {
        assert_eq!(home.write_at(&home.members[0], Utc::now()).1, output);
    }
    let worker = bob();
    let lease = working
        .lease_for_member(worker.id(), signed(Utc::now()), offer())
        .await
        .unwrap()
        .unwrap();
    let id = &lease.lease_id;
    assert_eq!(lease.output_to_score.is_some(), scoring);
    if scoring {
        working
            .fetch_score_input(worker.id(), id.clone())
            .await
            .unwrap();
    } else {
        working
            .store_output(&worker.id(), id, output.as_bytes(), Utc::now())
            .unwrap();
    }
    let scores: &[f64] = if scoring { &MADE_UP } else { &[] };
    let note = receipt(&worker, &lease, &output, scores);
    working
        .submit_receipt(&worker.id(), id, &note, Utc::now())
        .unwrap();
    working.submit_delivery(HOME, id).await.unwrap();
    (working, lease)
}

async fn decide(home: &Home, working: &Arc<Broker>, scores: &[f64]) {
    for member in &home.members[1..3] {
        home.score_at(member, &text(0, "text "), scores, Utc::now());
    }
    let peer = PeerBroker::new(working.config(), HOME).unwrap();
    peer.sync_account(working).await.unwrap();
}

#[tokio::test]
async fn a_review_after_sync_is_read_only_even_after_removing_the_peer() {
    for scoring in [false, true] {
        let mut home = guild(4);
        let (working, lease) = deliver(&mut home, scoring).await;
        let id = &lease.lease_id;
        let before = PeerCheck::load(working.config(), id).unwrap_err();
        assert!(before.to_string().contains("peer sync"));
        let deciding = if scoring { FITTING } else { ODD };
        decide(&home, &working, &deciding).await;
        let account = working.received_account(HOME).unwrap();
        let credit = working.peer_credit(HOME).unwrap();
        let mut config = working.config().clone();
        config.peers.clear();
        let check = PeerCheck::load(&config, id).unwrap();
        assert_eq!(check.peer(), HOME);
        assert_eq!(check.number(), 1);
        assert_eq!(check.proof().delivery().lease_id, *id);
        assert!(check.permits(CUDA, 16, &[]));
        assert!(!check.permits(MLX, 16, &[]));
        assert!(!check.permits(CUDA, 15, &[]));
        assert!(!check.permits(CUDA, 16, &[hearth_core::WorkloadPrimitive::EvalShard]));
        let matching = check.score_with(CUDA, &Model(deciding)).await.unwrap();
        assert!(matching.confirmed());
        let other = if scoring { MADE_UP } else { FITTING };
        let different = check.score_with(CUDA, &Model(other)).await.unwrap();
        assert!(!different.repeated && !different.confirmed());
        assert_eq!(working.received_account(HOME).unwrap(), account);
        assert_eq!(working.peer_credit(HOME).unwrap(), credit);
        let member = working.member_status(&bob().id(), Utc::now()).unwrap();
        assert_eq!((member.balance_ncu, member.open_cases), (0.0, 0));
    }
}

/// An account can contain entries even when a peer supplies no usable evidence.
#[tokio::test]
async fn a_decision_counts_but_empty_evidence_cannot_substantiate_it() {
    use hearth_core::{GuildAccount, LeaseOutcome};

    let mut home = guild(4);
    let (working, lease) = deliver(&mut home, false).await;
    let id = &lease.lease_id;
    let key = hearth_daemon::broker_key(&home.config.data_dir).unwrap();
    let mut book = GuildAccount::default();
    let entry = book
        .add(
            id,
            LeaseOutcome::Refuted {
                scores: vec![],
                completions: vec![],
            },
        )
        .unwrap();
    let page = book.sign(HOME, AWAY, vec![entry.clone()], &key);
    working.follow_account(HOME, page, Utc::now()).unwrap();
    let before = working.peer_credit(HOME).unwrap();
    let err = PeerCheck::load(working.config(), id)
        .unwrap_err()
        .to_string();
    assert!(err.contains("deciding receipts"), "{err}");
    assert_eq!(working.received_entry(HOME, 1).unwrap(), entry);
    assert_eq!(working.peer_credit(HOME).unwrap(), before);
    assert_eq!(
        working
            .member_status(&bob().id(), Utc::now())
            .unwrap()
            .open_cases,
        0
    );
}

#[tokio::test]
async fn neither_a_payment_nor_an_unrelated_lease_needs_a_check() {
    let mut home = guild(4);
    let (working, lease) = deliver(&mut home, false).await;
    decide(&home, &working, &FITTING).await;
    let config = working.config();
    let why = PeerCheck::load(config, &lease.lease_id)
        .unwrap_err()
        .to_string();
    assert!(why.contains("did not refute"), "{why}");
    assert!(PeerCheck::load(config, &"f".repeat(32)).is_err());
    assert!(PeerCheck::load(config, "0").is_err());
    assert_eq!(
        working.peer_status(HOME).unwrap().earnings,
        [(bob().id(), 1.0)]
    );
}

#[tokio::test]
async fn a_check_needs_both_the_original_output_and_the_latest_signed_account() {
    use hearth_core::{GuildAccount, LeaseOutcome};

    let mut home = guild(4);
    let (working, lease) = deliver(&mut home, false).await;
    let id = &lease.lease_id;
    decide(&home, &working, &ODD).await;
    let config = working.config();
    let first = working.received_entry(HOME, 1).unwrap();
    let mut book = GuildAccount::default();
    book.add(id, first.outcome).unwrap();
    let mut entries = vec![];
    for n in 2..=2500 {
        entries.push(
            book.add(
                &format!("{n:032x}"),
                LeaseOutcome::Unpaid {
                    reason: "no decision".into(),
                },
            )
            .unwrap(),
        );
        if n % 1000 == 0 || n == 2500 {
            let key = hearth_daemon::broker_key(&home.config.data_dir).unwrap();
            let page = book.sign(HOME, AWAY, std::mem::take(&mut entries), &key);
            working.follow_account(HOME, page, Utc::now()).unwrap();
        }
    }
    let check = PeerCheck::load(config, id).unwrap();
    assert_eq!(check.number(), 1);
    let output = config
        .data_dir
        .join("outputs")
        .join(&check.proof().delivery().output_sha256);
    let original = std::fs::read(&output).unwrap();
    std::fs::write(&output, text(0, "other ")).unwrap();
    let err = PeerCheck::load(config, id).unwrap_err().to_string();
    assert!(err.contains("stored output"), "{err}");
    std::fs::write(&output, original).unwrap();
    PeerCheck::load(config, id).unwrap();
    let db = rusqlite::Connection::open(config.data_dir.join("guild.db")).unwrap();
    db.execute("UPDATE received_entries SET entry = replace(entry, 'no decision', 'late') WHERE number = 2499", []).unwrap();
    let err = PeerCheck::load(config, id).unwrap_err().to_string();
    assert!(err.contains("continuation"), "{err}");
}

struct AllPlaces {
    batches: std::sync::Mutex<Vec<Vec<u32>>>,
    odd: u32,
    omit_one: bool,
    change_labels: bool,
}

impl Runner for AllPlaces {
    fn run<'a>(&'a self, _: &'a Lease) -> Running<'a, ShardOutput> {
        panic!("only scoring is requested")
    }

    fn score<'a>(&'a self, lease: &'a Lease, bytes: &'a [u8]) -> Running<'a, ShardScores> {
        assert_eq!(lease.output_to_score, Some(sha256_hex(bytes)));
        let places = &lease.completions_to_score;
        self.batches.lock().unwrap().push(places.clone());
        Box::pin(async move {
            let mut scores: Vec<_> = places
                .iter()
                .map(|&i| Score::from([0.0, if i == self.odd { 30.0 } else { 0.0 }]))
                .collect();
            if self.omit_one {
                scores.pop();
            }
            let mut metrics = std::collections::BTreeMap::new();
            if self.change_labels && places[0] > 0 {
                metrics.insert(hearth_core::PASS_RATE.into(), 0.5);
            }
            Ok(ShardScores { scores, metrics })
        })
    }
}

#[tokio::test]
async fn a_completion_outside_the_sample_changes_the_ranks_but_never_the_verdict() {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    let working = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
    home.stay_awake(Utc::now());
    home.submit(
        &manifest("many", 1).replace("rollouts_per_prompt = 4", "rollouts_per_prompt = 132"),
    );
    let lease = working
        .lease_for_member(bob().id(), signed(Utc::now()), offer())
        .await
        .unwrap()
        .unwrap();
    let id = &lease.lease_id;
    let mut output = String::new();
    for i in 0..132 {
        output.push_str(&format!(
            "{{\"item\":0,\"rollout\":{i},\"text\":\"{i}\",\"finish_reason\":\"stop\"}}\n"
        ));
    }
    working
        .store_output(&bob().id(), id, output.as_bytes(), Utc::now())
        .unwrap();
    working
        .submit_receipt(
            &bob().id(),
            id,
            &receipt(&bob(), &lease, &output, &[]),
            Utc::now(),
        )
        .unwrap();
    working.submit_delivery(HOME, id).await.unwrap();
    for m in &home.members[..2] {
        home.score_at(m, &output, &[20.0; 128], Utc::now());
    }
    PeerBroker::new(&config, HOME)
        .unwrap()
        .sync_account(&working)
        .await
        .unwrap();
    let check = PeerCheck::load(&config, id).unwrap();
    let places = check.proof().places();
    assert_eq!(places.len(), 128);
    let odd = (0..132).find(|i| !places.contains(i)).unwrap();
    let mut runner = AllPlaces {
        batches: Default::default(),
        odd,
        omit_one: false,
        change_labels: false,
    };
    let review = check.score_with(CUDA, &runner).await.unwrap();
    assert_eq!(
        *runner.batches.lock().unwrap(),
        [(0..128).collect::<Vec<_>>(), (128..132).collect()]
    );
    assert_eq!(review.comparisons.len(), 128);
    assert!(review.supported && !review.repeated && !review.confirmed());
    assert_eq!(review.sample_evidence, 0.0);
    assert!(review.whole_evidence > hearth_core::likelihood::evidence_limit());
    assert_eq!(review.strongest_evidence, review.whole_evidence);
    for (c, &place) in review.comparisons.iter().zip(places) {
        assert_eq!((c.place, c.temperature_rank, c.foreign_rank), (place, 1, 2));
    }
    runner.odd = places[127];
    let named = check.score_with(CUDA, &runner).await.unwrap();
    assert!(named.repeated && !named.confirmed());
    assert_eq!(named.comparisons[127].foreign_rank, 1);
    runner.omit_one = true;
    let err = check.score_with(CUDA, &runner).await.unwrap_err();
    assert!(err.to_string().contains("wrong number of scores"));
    runner.omit_one = false;
    runner.change_labels = true;
    let err = check.score_with(CUDA, &runner).await.unwrap_err();
    assert!(err.to_string().contains("labels changed"));
}

#[tokio::test]
async fn peer_check_uses_local_settings_without_reading_a_worker_key() {
    use std::fs;
    use std::process::Command;

    let mut home = guild(4);
    let (working, lease) = deliver(&mut home, false).await;
    let root = home.dir.path();
    let guild = |runtime: &str| {
        fs::write(
            root.join("guild.toml"),
            format!("domain = '{AWAY}'\ndata_dir = 'working'\napproved_runtimes = ['{runtime}']\n"),
        )
        .unwrap();
    };
    let run = || {
        let output = Command::new(env!("CARGO_BIN_EXE_hearthd"))
            .current_dir(root)
            .args(["peer", "check", &lease.lease_id])
            .output()
            .unwrap();
        assert!(!output.status.success());
        (
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    guild(CUDA);
    assert!(run().1.contains("peer sync"));
    decide(&home, &working, &ODD).await;
    let worker = |memory: u32, kind: &str| {
        fs::write(root.join("worker.toml"), format!(
            "broker = 'unused'\nidentity = 'missing.key'\nvram_gb = {memory}\nprimitives = ['{kind}']\n\
             [[runtimes]]\nreference = '{CUDA}'\nrunner = 'vllm'\n"
        )).unwrap();
    };
    worker(15, "data.synth");
    let (out, err) = run();
    assert!(
        out.contains(&format!("peer={HOME} entry=1 lease={}", lease.lease_id)),
        "{out}"
    );
    assert!(out.contains("delivery=text"));
    assert!(err.contains("no approved scoring runtime"), "{err}");
    worker(16, "eval.shard");
    assert!(run().1.contains("no approved scoring runtime"));
    worker(16, "data.synth");
    guild(MLX);
    assert!(run().1.contains("no approved scoring runtime"));
    guild(CUDA);
    // Our test digest and the installed vLLM driver's digest are different.
    let error = run().1;
    assert!(error.contains("this runner only serves"), "{error}");
    assert!(!root.join("missing.key").exists());
}

#[tokio::test]
async fn the_saved_job_lease_and_member_receipt_must_describe_one_delivery() {
    let mut home = guild(4);
    let (working, lease) = deliver(&mut home, true).await;
    decide(&home, &working, &FITTING).await;
    let config = working.config();
    let root = config.data_dir.join("guild.db");
    let db = rusqlite::Connection::open(root).unwrap();
    let id = &lease.lease_id;
    let load = || PeerCheck::load(config, id);

    for (table, column, field, value, message) in [
        (
            "relay_jobs",
            "signed",
            "signature",
            "''",
            "manifest signature",
        ),
        ("relays", "lease", "items_end", "2", "signed job"),
        (
            "relays",
            "lease",
            "workload.dataset_items",
            "2",
            "signed job",
        ),
        (
            "relays",
            "lease",
            "output_to_score",
            "NULL",
            "receipt does not match",
        ),
        ("relays", "lease", "max_output_bytes", "12", "stored output"),
        (
            "borrowed_leases",
            "receipt",
            "runtime",
            "'different'",
            "receipt does not match",
        ),
        (
            "borrowed_leases",
            "receipt",
            "signature",
            "''",
            "delivery does not match",
        ),
    ] {
        load().unwrap();
        let original: String = db
            .query_row(&format!("SELECT {column} FROM {table}"), [], |r| r.get(0))
            .unwrap();
        let update = format!("UPDATE {table} SET {column} = ");
        let sql = format!("{update}json_set({column}, '$.{field}', {value})");
        assert_eq!(db.execute(&sql, []).unwrap(), 1);
        let err = load().unwrap_err().to_string();
        assert!(err.contains(message), "{field} {err}");
        assert_eq!(db.execute(&(update + "?1"), [original]).unwrap(), 1);
    }
    load().unwrap();
}
