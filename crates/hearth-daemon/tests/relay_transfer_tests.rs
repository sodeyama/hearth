//! Drop acknowledgements after the requesting broker has accepted the message.

mod home;
mod relay;
mod wire;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use chrono::{Duration, Utc};
use hearth_client::ClientError;
use hearth_client::api::Lease;
use hearth_client::auth::SIGNATURE_HEADER;
use hearth_daemon::{Broker, GuildConfig, PeerBroker, PeerError, router};
use home::*;

#[derive(Default)]
struct Counts {
    uploads: AtomicU32,
    receipts: AtomicU32,
    renewals: AtomicU32,
    returns: AtomicU32,
}

async fn pair(home: &mut Home) -> (GuildConfig, Arc<Counts>, Arc<Broker>, Lease) {
    let mut config = relay::connect(home).await;
    let calls = Arc::new(Counts::default());
    let watch = calls.clone();
    let drop_first = from_fn(move |request: Request, next: Next| {
        let calls = watch.clone();
        async move {
            let counter = match request.uri().path().rsplit('/').next() {
                Some("output") => Some(&calls.uploads),
                Some("receipt") => Some(&calls.receipts),
                Some("renew") => Some(&calls.renewals),
                Some("release") => Some(&calls.returns),
                _ => None,
            };
            let mut reply = next.run(request).await;
            if counter.is_some_and(|c| c.fetch_add(1, Ordering::SeqCst) == 0)
                && reply.status().is_success()
            {
                assert!(reply.headers_mut().remove(SIGNATURE_HEADER).is_some());
            }
            reply
        }
    });
    let app = router(Arc::new(open(&home.config))).layer(drop_first);
    relay::replace_peer(&mut config, app).await;
    home.stay_awake(Utc::now());
    home.submit(&manifest("visit", 1));
    let broker = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
    let lease = broker
        .lease_for_member(bob().id(), signed(Utc::now()), offer())
        .await
        .unwrap()
        .unwrap();
    (config, calls, broker, lease)
}

fn unconfirmed<T>(reply: Result<T, PeerError>) {
    assert!(matches!(
        reply,
        Err(PeerError::Client(ClientError::Unproven { .. }))
    ));
}

fn hand_in(broker: &Broker, lease: &Lease) -> String {
    let worker = bob();
    let output = text(lease.items_start, "ready");
    let sent = receipt(&worker, lease, &output, &[]);
    let id = &lease.lease_id;
    let now = Utc::now();
    broker
        .store_output(&worker.id(), id, output.as_bytes(), now)
        .unwrap();
    broker.submit_receipt(&worker.id(), id, &sent, now).unwrap();
    output
}

#[tokio::test]
async fn a_lost_upload_and_receipt_survive_restarts_and_pay_once() {
    for verdict_first in [false, true] {
        let mut home = guild(4);
        let (config, calls, broker, lease) = pair(&mut home).await;
        let output = hand_in(&broker, &lease);
        let now = Utc::now();
        unconfirmed(broker.forward_one(HOME, now).await);
        assert_eq!(calls.uploads.load(Ordering::SeqCst), 1);
        assert_eq!(calls.receipts.load(Ordering::SeqCst), 0);
        drop(broker);

        let broker = Arc::new(open(&config));
        assert!(!broker.forward_one(HOME, now).await.unwrap());
        unconfirmed(broker.forward_one(HOME, now + Duration::seconds(11)).await);
        assert_eq!(calls.receipts.load(Ordering::SeqCst), 1);
        assert_eq!(broker.peer_status(HOME).unwrap().working, 1);
        assert_eq!(broker.peer_credit(HOME).unwrap().delivered_ncu, 1.0);
        drop(broker);

        let broker = Arc::new(open(&config));
        let peer = PeerBroker::new(&config, HOME).unwrap();
        for member in &home.members[..2] {
            home.score_at(member, &output, &FITTING, Utc::now());
        }
        if verdict_first {
            peer.sync_account(&broker).await.unwrap();
        }
        // Simulate the scheduled retry coming due while the broker was down.
        let db = rusqlite::Connection::open(config.data_dir.join("guild.db")).unwrap();
        let due = db
            .execute("UPDATE relay_queue SET next_try = 0", [])
            .unwrap();
        assert_eq!(due, usize::from(!verdict_first));
        let server = relay::serve_member(broker.clone()).await;
        let worker = server.member(&bob());
        for _ in 0..200 {
            worker.member_status().await.unwrap();
            let n: i64 = db
                .query_row("SELECT COUNT(*) FROM relay_queue", [], |row| row.get(0))
                .unwrap();
            if n == 0 {
                break;
            }
        }
        let n: i64 = db
            .query_row("SELECT COUNT(*) FROM relay_queue", [], |row| row.get(0))
            .unwrap();
        assert_eq!(n, 0);
        let retries = u32::from(!verdict_first);
        assert_eq!(calls.uploads.load(Ordering::SeqCst), 2 + retries);
        assert_eq!(calls.receipts.load(Ordering::SeqCst), 1 + retries);
        let account = peer.sync_account(&broker).await.unwrap();
        assert_eq!((account.number, account.total_ncu), (1, 1.0));
        let status = broker.peer_status(HOME).unwrap();
        assert_eq!(status.working, 0);
        assert_eq!(status.earnings, [(bob().id(), 1.0)]);
        assert_eq!(broker.peer_credit(HOME).unwrap().delivered_ncu, 1.0);
    }
}

#[tokio::test]
async fn only_confirmation_or_expiry_can_free_a_reservation() {
    let mut home = guild(4);
    let (config, calls, broker, lease) = pair(&mut home).await;
    let id = &lease.lease_id;
    let renew = || broker.renew_for_member(bob().id(), id.clone(), signed(Utc::now()));
    unconfirmed(renew().await);
    assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 1.0);
    assert!(renew().await.unwrap() >= lease.expires_at);
    assert_eq!(calls.renewals.load(Ordering::SeqCst), 2);
    let now = Utc::now();
    broker
        .release_lease(&bob().id(), id, &signed(now), now)
        .unwrap();
    unconfirmed(broker.forward_one(HOME, now).await);
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 0);
    assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 1.0);
    drop(broker);

    let broker = Arc::new(open(&config));
    let retry = |s| broker.forward_one(HOME, now + Duration::seconds(s));
    assert!(
        matches!(retry(11).await, Err(PeerError::Client(ClientError::Refused { status, .. })) if status.is_client_error())
    );
    assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 0.0);
    assert!(!retry(22).await.unwrap());
    assert_eq!(calls.returns.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_receipt_that_really_arrives_too_late_still_costs_the_quote() {
    let mut home = guild(4);
    let (_config, calls, broker, lease) = pair(&mut home).await;
    hand_in(&broker, &lease);
    home.broker.tick(lease.expires_at).unwrap();
    let send = || broker.forward_one(HOME, lease.expires_at);
    assert!(
        matches!(send().await, Err(PeerError::Client(ClientError::Refused { status, .. })) if status.is_client_error())
    );
    assert_eq!(calls.receipts.load(Ordering::SeqCst), 1);
    assert_eq!(broker.peer_status(HOME).unwrap().working, 0);
    let credit = broker.peer_credit(HOME).unwrap();
    assert_eq!(credit.delivered_ncu, 1.0);
    assert_eq!(credit.max_quote(1.0).unwrap(), 0.0);
    assert!(
        !broker
            .forward_one(HOME, lease.expires_at + Duration::seconds(11))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn check_the_file_again_before_recording_or_forwarding_it() {
    let output = text(0, "piano");
    let changed = text(0, "flute");
    assert_eq!(output.len(), changed.len());
    let mut home = guild_with(4, |config| config.policy.max_output_bytes = output.len());
    let (config, calls, broker, lease) = pair(&mut home).await;
    let sent = receipt(&bob(), &lease, &output, &[]);
    let id = &lease.lease_id;
    let now = Utc::now();
    let digest = broker
        .store_output(&bob().id(), id, output.as_bytes(), now)
        .unwrap();
    let path = config.data_dir.join("outputs").join(digest);
    let submit = || broker.submit_receipt(&bob().id(), id, &sent, now);
    std::fs::write(&path, &changed).unwrap();
    assert!(submit().is_err());
    assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 1.0);
    std::fs::write(&path, &output).unwrap();
    submit().unwrap();
    drop(broker);

    let broker = Arc::new(open(&config));
    for (i, contents) in [format!("{output} "), changed].into_iter().enumerate() {
        std::fs::write(&path, contents).unwrap();
        let next = now + Duration::seconds(11 * i as i64);
        assert!(matches!(
            broker.forward_one(HOME, next).await,
            Err(PeerError::Account(_))
        ));
        assert_eq!(calls.uploads.load(Ordering::SeqCst), 0);
    }
    std::fs::write(&path, output).unwrap();
    unconfirmed(broker.forward_one(HOME, now + Duration::seconds(22)).await);
    assert_eq!(calls.uploads.load(Ordering::SeqCst), 1);
    assert_eq!(broker.peer_credit(HOME).unwrap().delivered_ncu, 1.0);
}
