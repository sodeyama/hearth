//! A member asks at home, even when the shard belongs to a peer.

mod home;
mod relay;
mod wire;

use std::sync::Arc;

use chrono::Utc;
use hearth_client::api::{Lease, SignedManifest};
use hearth_daemon::{Broker, GuildConfig};
use home::*;

fn working(config: &GuildConfig) -> Arc<Broker> {
    Arc::new(open(config).with_peer_limit(HOME, 10.0).unwrap())
}

#[tokio::test]
async fn a_copy_gets_the_same_lease_even_after_a_restart() {
    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("shared", 4));
    config.policy.max_leases_per_worker = 1;
    let request = signed(Utc::now());
    let broker = working(&config);
    let id = bob().id();
    let poll = || broker.lease_for_member(id.clone(), request.clone(), offer());
    let (one, two) = tokio::join!(poll(), poll());
    let lease = one.unwrap().unwrap();
    assert_eq!(two.unwrap().unwrap(), lease);
    let restarted = working(&config);
    assert_eq!(
        restarted
            .lease_for_member(id.clone(), request, offer())
            .await
            .unwrap()
            .unwrap(),
        lease
    );
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 1);
    assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 1.0);
    let now = Utc::now();
    let err = broker
        .request_lease(&id, &signed(now), &offer(), now)
        .unwrap_err();
    assert!(err.to_string().contains("too many active leases"));
    assert!(
        broker
            .request_lease(&eve().id(), &signed(now), &offer(), now)
            .unwrap()
            .is_none()
    );
    let db = rusqlite::Connection::open(config.data_dir.join("guild.db")).unwrap();
    let (saved, proof): (String, String) = db
        .query_row(
            "SELECT lease, signed FROM relays, relay_jobs WHERE lease_id = ?1 AND job_id = ?2",
            (&lease.lease_id, &job),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Lease>(&saved).unwrap(), lease);
    assert_eq!(
        serde_json::from_str::<SignedManifest>(&proof).unwrap(),
        home.broker.signed_manifest(&job).unwrap()
    );
}

#[tokio::test]
async fn an_empty_answer_stays_empty_when_a_peer_adds_work() {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    let broker = working(&config);
    let request = signed(Utc::now());
    let poll = |request| broker.lease_for_member(bob().id(), request, offer());
    assert!(poll(request.clone()).await.unwrap().is_none());
    home.submit(&manifest("new", 1));
    assert!(poll(request).await.unwrap().is_none());
    assert!(poll(signed(Utc::now())).await.unwrap().is_some());
}
