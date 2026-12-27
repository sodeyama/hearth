//! A worker talks only to its own Guild. Both brokers use their real HTTP routes.

mod home;
mod relay;
mod wire;

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use hearth_client::Client;
use hearth_client::api::Lease;
use hearth_core::{Score, ShardOutput};
use hearth_daemon::{Broker, PeerBroker, Runner, Running, ShardScores, Worker};
use home::*;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

struct Model;

impl Runner for Model {
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a, ShardOutput> {
        Box::pin(async move {
            Ok(ShardOutput {
                bytes: text(lease.items_start, "answer").into_bytes(),
                metrics: Default::default(),
            })
        })
    }

    fn score<'a>(&'a self, lease: &'a Lease, output: &'a [u8]) -> Running<'a, ShardScores> {
        assert_eq!(output, text(lease.items_start, "text ").as_bytes());
        let scores = FITTING.map(|n| Score::from([n, 0.0])).to_vec();
        Box::pin(async move {
            Ok(ShardScores {
                scores,
                metrics: Default::default(),
            })
        })
    }
}

/// Wait for the signed answer to the receipt. Each round also checks that
/// the local broker answers while it has work in flight.
async fn wait_for_sender(client: &Client, broker: &Broker) {
    let db = rusqlite::Connection::open(broker.config().data_dir.join("guild.db")).unwrap();
    for _ in 0..200 {
        client.member_status().await.unwrap();
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM relay_queue", [], |row| row.get(0))
            .unwrap();
        if count == 0 {
            return;
        }
    }
    panic!("the transfer did not finish");
}

async fn run(client: &Client, broker: &Broker) {
    let worker = Worker::with_runner(client.clone(), CUDA, Box::new(Model));
    let stop = CancellationToken::new();
    timeout(Duration::from_secs(30), worker.run(&stop, true))
        .await
        .unwrap()
        .unwrap();
    wait_for_sender(client, broker).await;
}

async fn pair(home: &mut Home) -> (Arc<Broker>, Client) {
    let mut config = relay::connect(home).await;
    config.peers[0].credit_limit_ncu = Some(1.0);
    home.stay_awake(Utc::now());
    let broker = Arc::new(open(&config));
    let server = relay::serve_member(broker.clone()).await;
    (broker, server.member(&bob()))
}

#[tokio::test]
async fn an_unchanged_worker_writes_through_two_brokers_and_is_paid_once() {
    let mut home = guild(4);
    let (broker, worker) = pair(&mut home).await;
    let job = home.submit(&manifest("two-guilds", 1));
    run(&worker, &broker).await;
    let output = text(0, "answer");
    let digest = hearth_client::auth::sha256_hex(output.as_bytes());
    for config in [&home.config, broker.config()] {
        let path = config.data_dir.join("outputs").join(&digest);
        assert_eq!(std::fs::read_to_string(path).unwrap(), output);
    }
    assert!(broker.jobs().unwrap().is_empty());
    assert_eq!(broker.peer_credit(HOME).unwrap().delivered_ncu, 1.0);
    assert_eq!(worker.member_status().await.unwrap().balance_ncu, 0.0);
    for member in &home.members[..2] {
        home.score_at(member, &output, &FITTING, Utc::now());
    }
    assert_eq!(home.broker.job_status(&job).unwrap().shards.verified, 1);
    let peer = PeerBroker::new(broker.config(), HOME).unwrap();
    for _ in 0..2 {
        let account = peer.sync_account(&broker).await.unwrap();
        assert_eq!((account.number, account.total_ncu), (1, 1.0));
        assert_eq!(
            broker.peer_status(HOME).unwrap().earnings,
            [(bob().id(), 1.0)]
        );
    }
    assert!(worker.member_status().await.unwrap().balance_ncu > 0.99);
}

#[tokio::test]
async fn an_unchanged_worker_can_also_score_a_local_writers_text() {
    let mut home = guild(4);
    let (broker, worker) = pair(&mut home).await;
    home.submit(&manifest("score", 1));
    let (_, output) = home.write_at(&home.members[0], Utc::now());
    run(&worker, &broker).await;
    assert_eq!(broker.peer_credit(HOME).unwrap().delivered_ncu, 1.0);
    home.score_at(&home.members[1], &output, &FITTING, Utc::now());
    let peer = PeerBroker::new(broker.config(), HOME).unwrap();
    let account = peer.sync_account(&broker).await.unwrap();
    assert_eq!((account.number, account.total_ncu), (1, 1.0));
    assert_eq!(
        broker.peer_status(HOME).unwrap().earnings,
        [(bob().id(), 1.0)]
    );
}
