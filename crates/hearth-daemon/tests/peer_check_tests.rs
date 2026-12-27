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
