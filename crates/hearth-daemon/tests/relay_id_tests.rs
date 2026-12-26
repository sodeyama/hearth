//! A worker must be able to name a lease with the ID alone.

mod book;
mod home;
mod relay;
mod wire;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use axum::response::IntoResponse;
use chrono::Utc;
use hearth_client::api::{Lease, SubmitJob};
use hearth_client::auth::{SIGNATURE_HEADER, answer_payload, manifest_payload};
use hearth_daemon::{GuildConfig, broker_key, create_missing_broker_key, router};
use home::*;

/// Start with one real lease from either our own Guild or a third one.
async fn original(home: &Home, config: &mut GuildConfig, local: bool) -> Lease {
    let mut source = config.clone();
    if !local {
        source.domain = THIRD.into();
        source.data_dir = home.dir.path().join("third");
        source.peers = vec![home.config.peers[0].clone()];
        create_missing_broker_key(&source.data_dir).unwrap();
    }
    let broker = Arc::new(open(&source));
    let guild = &source.domain;
    let now = Utc::now();
    let alice = node("alice", guild, 31);
    broker.add_member(alice.identity.clone(), now).unwrap();
    for i in 0..4 {
        let judge = node(&format!("judge{i}"), guild, 32 + i);
        broker.add_member(judge.identity.clone(), now).unwrap();
        broker
            .request_lease(&judge.id(), &signed(now), &offer(), now)
            .unwrap();
    }
    let manifest = manifest("original", 1).replace(HOME, guild);
    let job = SubmitJob {
        signature: alice.key.sign(&manifest_payload(guild, &manifest)),
        manifest,
    };
    broker.submit_job(&alice.identity, &job, &[], now).unwrap();
    if local {
        return broker
            .request_lease(&bob().id(), &signed(now), &offer(), now)
            .unwrap()
            .unwrap();
    }
    let server = relay::serve_member(broker).await;
    let mut third = home.config.peers[1].clone();
    third.public_key = server.key;
    third.broker = Some(format!("http://{}", server.address));
    config.peers.push(third);
    let worker = Arc::new(open(config).with_peer_limit(THIRD, 1.0).unwrap());
    worker
        .lease_for_member(bob().id(), signed(now), offer())
        .await
        .unwrap()
        .unwrap()
}

/// The peer proposes an old ID once. Its next offer has a fresh ID.
async fn repeat_once(home: &Home, config: &mut GuildConfig, id: &str) {
    let now = Utc::now();
    home.stay_awake(now);
    home.submit(&manifest("second", 2));
    let mut repeated = home.lend(&bob(), now).unwrap();
    repeated.lease_id = id.into();
    let body = serde_json::to_vec(&repeated).unwrap();
    let key = Arc::new(broker_key(&home.config.data_dir).unwrap());
    let first = Arc::new(AtomicBool::new(true));
    let reply = from_fn(move |request: Request, next: Next| {
        let reuse = request.uri().path() == "/v1/leases" && first.swap(false, Ordering::SeqCst);
        let body = body.clone();
        let key = key.clone();
        async move {
            if reuse {
                let question = request.headers()[SIGNATURE_HEADER].to_str().unwrap();
                let signature = key.sign(&answer_payload(question, 200, &body));
                return ([(SIGNATURE_HEADER, signature)], body).into_response();
            }
            next.run(request).await
        }
    });
    let app = router(Arc::new(open(&home.config))).layer(reply);
    relay::replace_peer(config, app).await;
}

#[tokio::test]
async fn a_repeated_id_never_replaces_or_returns_the_first_lease() {
    for local in [true, false] {
        let mut home = guild(4);
        let mut config = relay::connect(&mut home).await;
        let prior = original(&home, &mut config, local).await;
        repeat_once(&home, &mut config, &prior.lease_id).await;
        let broker = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
        let poll = || broker.lease_for_member(bob().id(), signed(Utc::now()), offer());
        let err = poll().await.unwrap_err();
        assert!(err.to_string().contains("already in use"), "{err}");
        assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 0.0);
        assert!(!broker.forward_one(HOME, Utc::now()).await.unwrap());
        let until = broker
            .renew_for_member(bob().id(), prior.lease_id.clone(), signed(Utc::now()))
            .await
            .unwrap();
        assert!(until >= prior.expires_at);
        let second = poll().await.unwrap().unwrap();
        assert_ne!(second.lease_id, prior.lease_id);
        assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 1.0);
    }
}

#[tokio::test]
async fn carrying_a_lease_by_hand_shares_the_worker_slots_ids_and_credit() {
    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    config.peers.push(home.config.peers[1].clone());
    config.policy.max_leases_per_worker = 1;
    home.stay_awake(Utc::now());
    home.submit(&manifest("next", 1));
    let broker = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
    let hold = |peer, worker: Node, id, quote| {
        let mut lease = book::lease(id, quote);
        lease.expires_at = Utc::now() + chrono::Duration::minutes(5);
        broker.hold_foreign_lease(peer, &worker.id(), &lease, 10.0)
    };
    // Even a caller with a higher limit must leave the configured limit intact.
    assert!(hold(HOME, bob(), 1, 1.5).is_err());
    hold(HOME, bob(), 1, 1.0).unwrap();
    assert!(
        broker
            .ask_peer(
                HOME,
                &eve().id(),
                &offer(),
                10.0,
                tokio::time::Instant::now() + std::time::Duration::from_secs(30)
            )
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 0);
    assert!(hold(THIRD, eve(), 1, 1.0).is_err());
    assert!(hold(THIRD, bob(), 2, 1.0).is_err());
    let poll = || broker.lease_for_member(bob().id(), signed(Utc::now()), offer());
    assert!(
        poll()
            .await
            .unwrap_err()
            .to_string()
            .contains("too many active leases")
    );
    broker
        .return_foreign_lease(HOME, &book::lease(1, 1.0).lease_id)
        .unwrap();
    assert!(hold(THIRD, eve(), 1, 1.0).is_err());
    let work = poll().await.unwrap().unwrap();
    assert!(
        broker
            .hold_foreign_lease(THIRD, &eve().id(), &work, 10.0)
            .is_err()
    );
    assert!(hold(THIRD, bob(), 2, 1.0).is_err());
    hold(THIRD, eve(), 2, 1.0).unwrap();
}
