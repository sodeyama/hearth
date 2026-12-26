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

#[tokio::test]
async fn the_smaller_output_limit_survives_a_restart_and_expiry_deletes_the_copy() {
    let mut home = guild_with(4, |config| config.policy.max_output_bytes = 5);
    let mut config = relay::connect(&mut home).await;
    config.policy.max_output_bytes = 10;
    home.stay_awake(Utc::now());
    home.submit(&manifest("small", 2));
    let worker = bob().id();
    let take = async |broker: Arc<Broker>| {
        broker
            .lease_for_member(worker.clone(), signed(Utc::now()), offer())
            .await
            .unwrap()
            .unwrap()
    };
    let one = take(working(&config)).await;
    assert_eq!(one.max_output_bytes, 5);
    config.policy.max_output_bytes = 2;
    let broker = working(&config);
    let two = take(broker.clone()).await;
    assert_eq!(two.max_output_bytes, 2);
    let put = |who: &str, lease: &Lease, bytes: &[u8]| {
        broker.store_output(who, &lease.lease_id, bytes, Utc::now())
    };
    assert!(put(&eve().id(), &one, b"one").is_err());
    assert!(put(&worker, &one, b"123456").is_err());
    assert!(put(&worker, &two, b"123").is_err());
    let digest = put(&worker, &one, b"12345").unwrap();
    assert_eq!(put(&worker, &one, b"12345").unwrap(), digest);
    assert!(put(&worker, &one, b"2").is_err());
    put(&worker, &two, b"12").unwrap();
    let path = config.data_dir.join("outputs").join(digest);
    assert_eq!(std::fs::read(&path).unwrap(), b"12345");
    broker.tick(two.expires_at).unwrap();
    assert!(!path.exists());
    assert_eq!(broker.peer_credit(HOME).unwrap().held_ncu, 0.0);
}

#[tokio::test]
async fn a_digest_alone_cannot_grant_access_to_a_local_file() {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    home.submit(&manifest("score", 1));
    let (_, output) = home.write_at(&home.members[0], Utc::now());
    let broker = working(&config);
    let worker = bob().id();
    let score = broker
        .lease_for_member(worker.clone(), signed(Utc::now()), offer())
        .await
        .unwrap()
        .unwrap();
    let id = &score.lease_id;
    let digest = score.output_to_score.unwrap();
    let path = config.data_dir.join("outputs").join(&digest);
    std::fs::write(&path, &output).unwrap();
    let read = |who: &str| broker.output_to_score(who, id, Utc::now());
    assert!(read(&worker).is_err());
    assert!(
        broker
            .store_output(&worker, id, output.as_bytes(), Utc::now())
            .is_err()
    );
    let remote = home.config.data_dir.join("outputs").join(&digest);
    std::fs::write(&remote, "other").unwrap();
    let fetch = || broker.fetch_score_input(worker.clone(), id.clone());
    assert!(fetch().await.is_err());
    assert!(read(&worker).is_err());
    std::fs::write(&remote, &output).unwrap();
    fetch().await.unwrap();
    assert!(read(&eve().id()).is_err());
    assert_eq!(read(&worker).unwrap().0, path);
}

fn queued(config: &GuildConfig) -> u32 {
    let db = rusqlite::Connection::open(config.data_dir.join("guild.db")).unwrap();
    db.query_row("SELECT COUNT(*) FROM relay_queue", [], |row| row.get(0))
        .unwrap()
}

#[tokio::test]
async fn a_delivery_requires_the_members_signature_the_text_and_the_right_labels() {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    relay::scored(&home, &config, "{\"a\":2}\n{\"a\":3}\n");
    let broker = working(&config);
    let worker = bob();
    for correct in [false, true] {
        let lease = broker
            .lease_for_member(worker.id(), signed(Utc::now()), offer())
            .await
            .unwrap()
            .unwrap();
        let id = &lease.lease_id;
        let item = lease.items_start;
        let answer = item + 2;
        let text: String = (0..4).map(|i| {
            format!(r#"{{"item":{item},"rollout":{i},"text":"{answer}","finish_reason":"stop","passed":{correct}}}"#) + "\n"
        }).collect();
        let mut result = receipt(&worker, &lease, &text, &[]);
        result.metrics.insert(
            hearth_core::PASS_RATE.into(),
            if correct { 1.0 } else { 0.0 },
        );
        let result = result.signed(&worker.key);
        let submit = |who: &Node, note: &_| broker.submit_receipt(&who.id(), id, note, Utc::now());
        assert!(submit(&worker, &result).is_err());
        let digest = broker
            .store_output(&worker.id(), id, text.as_bytes(), Utc::now())
            .unwrap();
        assert_eq!(queued(&config), 0);
        if !correct {
            assert!(submit(&worker, &result).is_err());
            assert!(broker.record_delivery(HOME, &result, Utc::now()).is_err());
            assert_eq!(broker.peer_credit(HOME).unwrap().delivered_ncu, 0.0);
            continue;
        }
        assert!(submit(&eve(), &result).is_err());
        assert!(submit(&worker, &result.clone().signed(&eve().key)).is_err());
        let mut wrong = result.clone();
        wrong.metrics.clear();
        assert!(submit(&worker, &wrong.signed(&worker.key)).is_err());
        let mut wrong = result.clone();
        wrong.scores.push([0.0, 0.0].into());
        assert!(submit(&worker, &wrong.signed(&worker.key)).is_err());
        assert_eq!(queued(&config), 0);
        submit(&worker, &result).unwrap();
        let again = open(&config);
        again.tick(lease.expires_at).unwrap();
        again
            .submit_receipt(&worker.id(), id, &result, lease.expires_at)
            .unwrap();
        let cost = again.peer_credit(HOME).unwrap();
        assert_eq!((cost.held_ncu, cost.delivered_ncu), (0.0, 1.0));
        assert_eq!(queued(&config), 1);
        let file = config.data_dir.join("outputs").join(&digest);
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
        assert!(!home.config.data_dir.join("outputs").join(digest).exists());
    }
}

#[tokio::test]
async fn closing_allows_renewal_return_and_delivery_of_existing_work() {
    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    home.submit(&manifest("existing", 4));
    let worker = bob();
    let broker = working(&config);
    let take = || broker.lease_for_member(worker.id(), signed(Utc::now()), offer());
    let first = take().await.unwrap().unwrap();
    let second = take().await.unwrap().unwrap();
    config.peers[0].closing = true;
    let again = working(&config);
    let now = Utc::now();
    assert!(
        again
            .lease_for_member(worker.id(), signed(now), offer())
            .await
            .unwrap()
            .is_none()
    );

    let id = &first.lease_id;
    let renew = signed(now);
    let extend = || again.renew_for_member(worker.id(), id.clone(), renew.clone());
    let end = extend().await.unwrap();
    assert!(end >= first.expires_at);
    assert_eq!(extend().await.unwrap(), end);
    assert!(
        again
            .renew_for_member(eve().id(), id.clone(), signed(now))
            .await
            .is_err()
    );
    let release = signed(now);
    let give_back = || again.release_lease(&worker.id(), id, &release, now);
    give_back().unwrap();
    assert!(give_back().is_err());
    assert!(again.store_output(&worker.id(), id, b"late", now).is_err());
    assert_eq!(again.peer_credit(HOME).unwrap().held_ncu, 2.0);
    assert!(again.forward_one(HOME, now).await.unwrap());
    assert_eq!(again.peer_credit(HOME).unwrap().held_ncu, 1.0);
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 1);

    let id = &second.lease_id;
    let output = text(second.items_start, "honest");
    let sent = receipt(&worker, &second, &output, &[]);
    again
        .store_output(&worker.id(), id, output.as_bytes(), now)
        .unwrap();
    again.submit_receipt(&worker.id(), id, &sent, now).unwrap();
    assert!(
        again
            .release_lease(&worker.id(), id, &signed(now), now)
            .is_err()
    );
    assert!(
        again
            .renew_for_member(worker.id(), id.clone(), signed(now))
            .await
            .is_err()
    );
    let next = Arc::new(open(&config));
    assert!(next.forward_one(HOME, now).await.unwrap());
    next.submit_receipt(&worker.id(), id, &sent, now).unwrap();
    assert!(!next.forward_one(HOME, now).await.unwrap());
    assert_eq!(queued(&config), 0);
    let remote = home
        .config
        .data_dir
        .join("outputs")
        .join(&sent.output_sha256);
    assert_eq!(std::fs::read_to_string(remote).unwrap(), output);
    let saved: String = home.read("SELECT receipt FROM leases WHERE receipt IS NOT NULL");
    assert_eq!(
        serde_json::from_str::<hearth_core::ShardReceipt>(&saved).unwrap(),
        sent
    );
}

#[tokio::test]
async fn a_score_input_must_fit_the_limit_before_the_worker_can_read_it() {
    for over in [0, 1] {
        let mut home = guild(4);
        let mut config = relay::connect(&mut home).await;
        home.stay_awake(Utc::now());
        home.submit(&manifest("score-limit", 1));
        let (_, text) = home.write_at(&home.members[0], Utc::now());
        config.policy.max_output_bytes = text.len() - over;
        let broker = working(&config);
        let worker = bob();
        let lease = broker
            .lease_for_member(worker.id(), signed(Utc::now()), offer())
            .await
            .unwrap()
            .unwrap();
        let id = &lease.lease_id;
        let note = receipt(&worker, &lease, &text, &FITTING);
        let path = config.data_dir.join("outputs").join(&note.output_sha256);
        let accepted = over == 0;
        assert_eq!(
            broker
                .fetch_score_input(worker.id(), id.clone())
                .await
                .is_ok(),
            accepted
        );
        assert_eq!(path.exists(), accepted);
        assert_eq!(
            broker.output_to_score(&worker.id(), id, Utc::now()).is_ok(),
            accepted
        );
        assert_eq!(
            broker
                .submit_receipt(&worker.id(), id, &note, Utc::now())
                .is_ok(),
            accepted
        );
        assert_eq!(queued(&config), u32::from(accepted));
    }
}
