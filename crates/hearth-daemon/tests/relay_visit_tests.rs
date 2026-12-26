//! Keep a long job list or one large dataset from hiding work that fits.

mod home;
mod relay;
mod wire;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use axum::response::IntoResponse;
use chrono::Utc;
use hearth_client::api::SignedManifest;
use hearth_client::auth::{SIGNATURE_HEADER, answer_payload, job_id, manifest_payload, sha256_hex};
use hearth_daemon::{InputStore, PeerBroker, broker_key, router};
use home::*;

#[tokio::test]
async fn ask_after_the_first_batch_and_continue_on_an_empty_answer() {
    for first_fits in [true, false] {
        let mut home = guild_with(4, |config| config.policy.overdraft_limit_ncu = -100.0);
        let mut config = relay::connect(&mut home).await;
        home.stay_awake(Utc::now());
        for i in 0..16 {
            let mut job = manifest(&format!("first-{i}"), 1);
            if !first_fits {
                job = job.replace("ncu_per_shard = 1.0", "ncu_per_shard = 2.0");
            }
            home.submit(&job);
        }
        let last = home.submit(&manifest("last", 1));
        home.db()
            .execute(
                "UPDATE jobs SET submitted_at = submitted_at + 1 WHERE id = ?1",
                [&last],
            )
            .unwrap();
        let requests = Arc::new(AtomicU32::new(0));
        let manifests = Arc::new(AtomicU32::new(0));
        let (calls, reads) = (requests.clone(), manifests.clone());
        let count = from_fn(move |request: Request, next: Next| {
            let path = request.uri().path();
            if path == "/v1/leases" {
                calls.fetch_add(1, Ordering::SeqCst);
            } else if path.ends_with("/manifest") {
                reads.fetch_add(1, Ordering::SeqCst);
            }
            next.run(request)
        });
        let app = router(Arc::new(open(&home.config))).layer(count);
        relay::replace_peer(&mut config, app).await;
        let worker = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
        let lease = worker
            .lease_for_member(bob().id(), signed(Utc::now()), offer())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lease.job_id == last, !first_fits);
        let extra = u32::from(!first_fits);
        assert_eq!(requests.load(Ordering::SeqCst), 1 + extra);
        assert_eq!(manifests.load(Ordering::SeqCst), 16 + extra);
    }
}

#[tokio::test]
async fn a_job_that_would_need_too_many_answers_leaves_room_for_the_next() {
    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    let small = home.submit(&manifest("small", 1));
    // Advertise a large job without allocating millions of rows in the test.
    let rows = "{\"a\":2}\n";
    let digest = sha256_hex(rows.as_bytes());
    let downloads = Arc::new(AtomicU32::new(0));
    let reads = downloads.clone();
    let hub = axum::Router::new().fallback(move || async move {
        reads.fetch_add(1, Ordering::SeqCst);
        rows
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, hub).await });
    let revision = "a".repeat(40);
    let manifest = manifest("large", 8_388_608)
        .replace("shard_size = 1", "shard_size = 1024")
        .replace(
            "hf://org/data",
            &format!("hf://datasets/lab/data@{revision}/sums.jsonl"),
        )
        .replace(&"3".repeat(64), &digest)
        + "[workload.verifier]\nname = \"hearth.verifiers.numeric_answer_v1\"\nanswer_field = \"a\"\n";
    let id = job_id(HOME, &home.alice.id(), &manifest);
    let proof = SignedManifest {
        signature: home.alice.key.sign(&manifest_payload(HOME, &manifest)),
        requester: home.alice.identity.clone(),
        manifest,
    };
    let mut list = home.broker.shared_jobs().unwrap();
    let mut large = list[0].clone();
    large.job_id = id.clone();
    large.name = "large".into();
    list.insert(0, large);
    let key = Arc::new(broker_key(&home.config.data_dir).unwrap());
    let path = format!("/v1/jobs/{id}/manifest");
    let extra = from_fn(move |request: Request, next: Next| {
        let body = match request.uri().path() {
            "/v1/jobs" => Some(serde_json::to_vec(&list).unwrap()),
            route if route == path => Some(serde_json::to_vec(&proof).unwrap()),
            _ => None,
        };
        let key = key.clone();
        async move {
            if let Some(body) = body {
                let question = request.headers()[SIGNATURE_HEADER].to_str().unwrap();
                let signature = key.sign(&answer_payload(question, 200, &body));
                return ([(SIGNATURE_HEADER, signature)], body).into_response();
            }
            next.run(request).await
        }
    });
    let app = router(Arc::new(open(&home.config))).layer(extra);
    relay::replace_peer(&mut config, app).await;
    let peer = PeerBroker::new(&config, HOME).unwrap();
    let large = peer.job(&id).await.unwrap();
    assert!(large.fits(&offer()));
    let inputs = InputStore::with_hub(config.data_dir.clone(), &address).unwrap();
    let worker = Arc::new(
        open(&config)
            .with_inputs(inputs)
            .with_peer_limit(HOME, 1.0)
            .unwrap(),
    );
    let lease = worker
        .lease_for_member(bob().id(), signed(Utc::now()), offer())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lease.job_id, small);
    assert_eq!(downloads.load(Ordering::SeqCst), 0);
    // A single expected answer fits. Prove that it reaches this very hub.
    let mut workload = large.manifest.workload;
    workload.dataset_items = 1;
    assert_eq!(worker.expected_answers(&workload).await.unwrap(), [2.0]);
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_second_manifest_can_stall_without_losing_the_first_job() {
    use std::time::Duration;
    use tokio::time::Instant;

    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    home.submit(&manifest("one", 1));
    home.submit(&manifest("two", 1));
    let jobs = home.broker.shared_jobs().unwrap();
    let second = format!("/v1/jobs/{}/manifest", jobs[1].job_id);
    let waiting = Arc::new(AtomicU32::new(0));
    let count = waiting.clone();
    let pause = from_fn(move |request: Request, next: Next| {
        let stall = request.uri().path() == second;
        let count = count.clone();
        async move {
            if stall {
                count.fetch_add(1, Ordering::SeqCst);
                return std::future::pending().await;
            }
            next.run(request).await
        }
    });
    let app = router(Arc::new(open(&home.config))).layer(pause);
    relay::replace_peer(&mut config, app).await;
    let worker = Arc::new(open(&config));
    let until = Instant::now() + Duration::from_secs(4);
    let work = worker
        .ask_peer(HOME, &bob().id(), &offer(), 1.0, until)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(waiting.load(Ordering::SeqCst), 1);
    assert_eq!(work.lease.job_id, jobs[0].job_id);
}
