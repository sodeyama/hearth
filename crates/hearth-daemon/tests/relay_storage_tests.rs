//! A relay shares the output directory with the jobs at home.

mod home;
mod relay;
mod wire;

use std::sync::Arc;

use chrono::Utc;
use hearth_client::api::{MAX_OUTPUT_BYTES, SubmitJob};
use hearth_client::auth::{manifest_payload, sha256_hex};
use home::*;

#[tokio::test]
async fn each_lease_keeps_a_shared_file_until_the_last_return() {
    for local_first in [false, true] {
        let mut home = guild(4);
        let config = relay::connect(&mut home).await;
        home.stay_awake(Utc::now());
        home.submit(&manifest("remote", 1));
        let broker = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
        let worker = bob().id();
        let foreign = broker
            .lease_for_member(worker.clone(), signed(Utc::now()), offer())
            .await
            .unwrap()
            .unwrap();
        let now = Utc::now();
        let manifest = manifest("local", 1)
            .replace(HOME, AWAY)
            .replace("github:alice", "github:eve");
        let job = SubmitJob {
            signature: eve().key.sign(&manifest_payload(AWAY, &manifest)),
            manifest,
        };
        let local_id = broker
            .submit_job(&eve().identity, &job, &[], now)
            .unwrap()
            .job_id;
        let local = broker
            .request_lease(&worker, &signed(now), &offer(), now)
            .unwrap()
            .unwrap();
        let (first, last) = if local_first {
            (local, foreign)
        } else {
            (foreign, local)
        };
        let output = text(0, "same");
        let path = config
            .data_dir
            .join("outputs")
            .join(sha256_hex(output.as_bytes()));
        for lease in [&first, &last] {
            broker
                .store_output(&worker, &lease.lease_id, output.as_bytes(), now)
                .unwrap();
        }
        for (lease, remains) in [(&first, true), (&last, false)] {
            broker
                .release_lease(&worker, &lease.lease_id, &signed(now), now)
                .unwrap();
            assert_eq!(
                broker.forward_one(HOME, now).await.unwrap(),
                lease.job_id != local_id
            );
            broker.tick(now).unwrap();
            assert_eq!(path.exists(), remains);
            if remains {
                assert_eq!(std::fs::read_to_string(&path).unwrap(), output);
            }
        }
    }
}

#[tokio::test]
async fn an_upload_must_fit_the_lease_even_if_the_broker_allows_more_now() {
    let mut home = guild_with(4, |config| config.policy.max_output_bytes = 5);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    home.submit(&manifest("five", 1));
    let broker = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
    let lease = broker
        .lease_for_member(bob().id(), signed(Utc::now()), offer())
        .await
        .unwrap()
        .unwrap();
    drop(broker);
    config.policy.max_output_bytes = MAX_OUTPUT_BYTES;
    let server = relay::serve_member(Arc::new(open(&config))).await;
    let worker = bob();
    let path = format!("/v1/leases/{}/output", lease.lease_id);
    let put = |body| {
        wire::signed_for(
            AWAY,
            &worker.id(),
            &worker.key,
            "PUT",
            &path,
            body,
            Utc::now(),
        )
    };
    server.send(&put(b"123456"), 413, false).await;
    server.send(&put(b"12345"), 200, false).await;
}

#[tokio::test]
async fn the_largest_valid_output_reaches_the_other_broker_intact() {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    home.submit(&manifest("largest", 1));
    let broker = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
    // Drive the queue explicitly so that the second transfer can be awaited.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = wire::Server {
        address: listener.local_addr().unwrap(),
        key: hearth_daemon::broker_key(&config.data_dir)
            .unwrap()
            .public_key(),
    };
    let app = hearth_daemon::router(broker.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let worker = server.member(&bob());
    let lease = worker.request_lease(&offer()).await.unwrap().unwrap();
    assert_eq!(lease.max_output_bytes, 64 * 1024 * 1024);
    let mut output = text(0, "");
    let at = output.find("\"text\":\"").unwrap() + "\"text\":\"".len();
    output.insert_str(at, &"x".repeat(MAX_OUTPUT_BYTES - output.len()));
    let result = receipt(&bob(), &lease, &output, &[]);
    let digest = worker
        .store_output(&lease.lease_id, output.into_bytes())
        .await
        .unwrap();
    assert_eq!(digest, result.output_sha256);
    worker.submit_receipt(&result).await.unwrap();
    assert!(broker.forward_one(HOME, Utc::now()).await.unwrap());
    assert_eq!(
        home.read::<i64>("SELECT COUNT(*) FROM leases WHERE receipt IS NOT NULL"),
        1
    );
    let path = home.config.data_dir.join("outputs").join(&digest);
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(bytes.len(), MAX_OUTPUT_BYTES);
    assert_eq!(sha256_hex(&bytes), digest);
}
