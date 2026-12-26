//! A lost connection must not leave the member behind a copy of its own poll.

mod home;
mod relay;
mod wire;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use chrono::Utc;
use hearth_client::api::Lease;
use hearth_daemon::{Broker, router};
use home::*;
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;
use tokio::time::timeout;
use wire::{Message, Server, signed_for};

fn request(method: &str, path: &str, bytes: &[u8]) -> Message {
    signed_for(
        AWAY,
        &bob().id(),
        &bob().key,
        method,
        path,
        bytes,
        Utc::now(),
    )
}

/// Stop the first reply after the other broker has acted on the request.
#[derive(Default)]
struct Gate {
    ready: Notify,
    resume: Notify,
    loans: AtomicU32,
    renewals: AtomicU32,
    returns: AtomicU32,
    uploads: AtomicU32,
    receipts: AtomicU32,
}

async fn setup(home: &mut Home) -> (Arc<Gate>, Arc<Broker>, Server) {
    let mut config = relay::connect(home).await;
    home.stay_awake(Utc::now());
    let gate = Arc::new(Gate::default());
    let watch = gate.clone();
    let observer = from_fn(move |request: Request, next: Next| {
        let gate = watch.clone();
        async move {
            let route = request.uri().path().rsplit('/').next().unwrap();
            let calls = match route {
                "leases" => Some(&gate.loans),
                "renew" => Some(&gate.renewals),
                "release" => Some(&gate.returns),
                "output" => Some(&gate.uploads),
                "receipt" => Some(&gate.receipts),
                _ => None,
            };
            let block = calls.is_some_and(|count| {
                count.fetch_add(1, Ordering::SeqCst) == 0 && route == "leases"
            });
            let answer = next.run(request).await;
            if block {
                gate.ready.notify_one();
                gate.resume.notified().await;
            }
            answer
        }
    });
    let app = router(Arc::new(open(&home.config))).layer(observer);
    relay::replace_peer(&mut config, app).await;
    let broker = Arc::new(open(&config).with_peer_limit(HOME, 4.0).unwrap());
    let server = relay::serve_member(broker.clone()).await;
    (gate, broker, server)
}

async fn abandon(server: &Server, message: &Message, gate: &Gate) {
    let mut partial = server.connect().await;
    partial
        .write_all(&message.bytes[..message.bytes.len() / 2])
        .await
        .unwrap();
    drop(partial);
    let mut first = server.connect().await;
    first.write_all(&message.bytes).await.unwrap();
    timeout(Duration::from_secs(15), gate.ready.notified())
        .await
        .unwrap();
    drop(first);
}

async fn copies(server: &Server, message: &Message, code: u16) -> String {
    let copy = || server.send(message, code, false);
    let (a, b) = tokio::join!(copy(), copy());
    assert_eq!(a, b);
    assert_eq!(copy().await, a);
    a
}

#[tokio::test]
async fn only_one_copy_reaches_the_peer_even_when_the_first_caller_hangs_up() {
    let mut home = guild(4);
    let (gate, broker, server) = setup(&mut home).await;
    home.submit(&manifest("many", 4));
    let poll = request(
        "POST",
        "/v1/leases?nonce=1",
        &serde_json::to_vec(&offer()).unwrap(),
    );
    abandon(&server, &poll, &gate).await;
    let mut original = server.connect().await;
    original.write_all(&poll.bytes).await.unwrap();
    gate.resume.notify_one();
    let saved = server.read(original, &poll, 200, false).await;
    assert_eq!(copies(&server, &poll, 200).await, saved);
    let lease: Lease = serde_json::from_str(&saved).unwrap();
    assert_eq!(gate.loans.load(Ordering::SeqCst), 1);
    let path = format!("/v1/leases/{}", lease.lease_id);
    let renew = request("POST", &format!("{path}/renew"), &[]);
    let end = server.send(&renew, 200, false).await;
    assert_eq!(copies(&server, &renew, 200).await, end);
    assert_eq!(gate.renewals.load(Ordering::SeqCst), 1);

    let output = text(lease.items_start, "work");
    let upload = request("PUT", &format!("{path}/output"), output.as_bytes());
    copies(&server, &upload, 200).await;
    assert_eq!(gate.uploads.load(Ordering::SeqCst), 0);
    let sent = receipt(&bob(), &lease, &output, &[]);
    let body = serde_json::to_vec(&sent).unwrap();
    let note = request("POST", &format!("{path}/receipt"), &body);
    copies(&server, &note, 204).await;
    let worker = server.member(&bob());
    let other = worker.request_lease(&offer()).await.unwrap().unwrap();
    let path = format!("/v1/leases/{}/release", other.lease_id);
    let release = request("POST", &path, &[]);
    server.send(&release, 204, false).await;
    copies(&server, &release, 409).await;
    for _ in 0..200 {
        worker.member_status().await.unwrap();
        if broker.peer_credit(HOME).unwrap().held_ncu == 0.0
            && gate.receipts.load(Ordering::SeqCst) > 0
        {
            break;
        }
    }
    assert_eq!(gate.loans.load(Ordering::SeqCst), 2);
    assert_eq!(gate.uploads.load(Ordering::SeqCst), 1);
    assert_eq!(gate.receipts.load(Ordering::SeqCst), 1);
    assert_eq!(gate.returns.load(Ordering::SeqCst), 1);
    let cost = broker.peer_credit(HOME).unwrap();
    assert_eq!((cost.held_ncu, cost.delivered_ncu), (0.0, 1.0));
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 1);
}

#[tokio::test]
async fn work_at_home_goes_first_even_if_it_appears_during_a_visit() {
    let mut home = guild(4);
    let (gate, broker, server) = setup(&mut home).await;
    home.submit(&manifest("peer-job", 3));
    let poll = request(
        "POST",
        "/v1/leases?nonce=2",
        &serde_json::to_vec(&offer()).unwrap(),
    );
    abandon(&server, &poll, &gate).await;
    // The broker heard from Bob before the network call. Let one minute
    // pass on his offer. Finishing the search must not renew it.
    let db = rusqlite::Connection::open(broker.config().data_dir.join("guild.db")).unwrap();
    let earlier = Utc::now().timestamp_millis() - 60_000;
    assert!(
        db.execute(
            "UPDATE offers SET asked_at = ?1 WHERE member_id = ?2",
            (earlier, bob().id())
        )
        .unwrap()
            > 0
    );
    let local = manifest("ours", 2)
        .replace(HOME, AWAY)
        .replace("github:alice", "github:eve");
    let job = server
        .member(&eve())
        .submit_job(local)
        .await
        .unwrap()
        .job_id;
    gate.resume.notify_one();
    let answer = server.send(&poll, 200, false).await;
    let first: Lease = serde_json::from_str(&answer).unwrap();
    assert_eq!(first.job_id, job);
    let asked: i64 = db
        .query_row(
            "SELECT MAX(asked_at) FROM offers WHERE member_id = ?1",
            [bob().id()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(asked, earlier);
    let next = server
        .member(&bob())
        .request_lease(&offer())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.job_id, job);
    assert_ne!(next.lease_id, first.lease_id);
    assert_eq!(gate.loans.load(Ordering::SeqCst), 1);
    assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 0.0);
    for _ in 0..200 {
        server.member(&bob()).member_status().await.unwrap();
        if home.broker.peer_status(AWAY).unwrap().open_shards == 0 {
            break;
        }
    }
    assert_eq!(gate.returns.load(Ordering::SeqCst), 1);
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 0);
}

#[tokio::test]
async fn the_second_worker_can_spend_the_last_credit_while_the_first_is_waiting() {
    let mut home = guild_with(4, |config| config.policy.overdraft_limit_ncu = -100.0);
    let (gate, broker, server) = setup(&mut home).await;
    home.submit(&manifest("last", 2).replace("ncu_per_shard = 1.0", "ncu_per_shard = 4.0"));
    let poll = request(
        "POST",
        "/v1/leases?nonce=3",
        &serde_json::to_vec(&offer()).unwrap(),
    );
    abandon(&server, &poll, &gate).await;
    let worker = server.member(&eve());
    let won = worker.request_lease(&offer()).await.unwrap().unwrap();
    assert_eq!(won.quoted_ncu, 4.0);
    gate.resume.notify_one();
    server.send(&poll, 409, false).await;
    for _ in 0..200 {
        worker.member_status().await.unwrap();
        if home.broker.peer_status(AWAY).unwrap().open_shards == 1 {
            break;
        }
    }
    assert_eq!(gate.loans.load(Ordering::SeqCst), 2);
    assert_eq!(gate.returns.load(Ordering::SeqCst), 1);
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 1);
    assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 4.0);
    worker.renew_lease(&won.lease_id).await.unwrap();
}

#[tokio::test]
async fn outstanding_debt_changes_the_order_of_visits() {
    use axum::Router;
    use axum::http::HeaderMap;
    use axum::routing::get;
    use hearth_client::auth::{SIGNATURE_HEADER, answer_payload};
    use hearth_core::{GuildAccount, LeaseOutcome, SecretKey};
    use tokio::net::TcpListener;

    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    home.submit(&manifest("many", 4));
    let calls = Arc::new(AtomicU32::new(0));
    let count = calls.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut other = home.config.peers[1].clone();
    other.broker = Some(format!("http://{}", listener.local_addr().unwrap()));
    config.peers.insert(0, other);
    let app = Router::new().route(
        "/v1/jobs",
        get(move |headers: HeaderMap| async move {
            count.fetch_add(1, Ordering::SeqCst);
            let question = headers[SIGNATURE_HEADER].to_str().unwrap();
            let signature =
                SecretKey::from_seed([11; 32]).sign(&answer_payload(question, 200, b"[]"));
            ([(SIGNATURE_HEADER, signature)], "[]")
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await });
    let db = rusqlite::Connection::open(config.data_dir.join("guild.db")).unwrap();
    for (domain, id, ncu) in [(HOME, "a".repeat(32), 1.5), (THIRD, "b".repeat(32), 1.0)] {
        let mut account = GuildAccount::default();
        let entry = account.add(&id, LeaseOutcome::Paid { ncu }).unwrap();
        db.execute(
            "INSERT INTO account_entries VALUES (?1, 1, ?2, ?3, ?4, ?5)",
            (
                domain,
                id,
                serde_json::to_string(&entry).unwrap(),
                ncu,
                account.digest,
            ),
        )
        .unwrap();
    }
    let broker = open(&config)
        .with_peer_limit(HOME, 4.0)
        .unwrap()
        .with_peer_limit(THIRD, 10.0)
        .unwrap();
    let server = relay::serve_member(Arc::new(broker)).await;
    let worker = server.member(&bob());
    let take = || async { worker.request_lease(&offer()).await.unwrap().unwrap() };
    take().await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // Holding the first lease leaves 0.5 NCU of work to do for HOME.
    take().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
