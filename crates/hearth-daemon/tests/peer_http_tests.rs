//! Only the peer that got a lease may use it (RFC-0008 §4.4).

mod home;
mod wire;

use chrono::Utc;
use hearth_client::api::{PublicationClaim, VerifiedOutput};
use hearth_client::{ClientError, StatusCode};
use hearth_core::{GuildAccount, LeaseOutcome};
use home::*;
use wire::*;

#[tokio::test]
async fn the_broker_only_signs_for_a_request_it_checked() {
    let home = guild_with(4, |config| config.policy.max_output_bytes = 64);
    let server = start(&home).await;
    let path = "/v1/leases";
    let mut bad = serde_json::to_value(ask_for(&bob(), vec![])).unwrap();
    for nested in [false, true] {
        let mut body = bad.clone();
        let here = if nested {
            &mut body["worker"]
        } else {
            &mut body
        };
        here["guild_domain"] = THIRD.into();
        let message = ask("POST", path, &serde_json::to_vec(&body).unwrap());
        let reason = server.send(&message, 400, true).await;
        assert!(reason.contains("unknown field"), "{reason}");
    }
    bad["rules"] = 0.into();
    let mut altered = ask("POST", path, &serde_json::to_vec(&bad).unwrap());
    server.send(&altered, 422, true).await;
    *altered.bytes.last_mut().unwrap() = b' ';
    server.send(&altered, 401, false).await;

    // A broken body that fits gets a signed explanation. Over the limit,
    // the broker cannot have checked what the sender signed.
    let mut json = vec![b' '; 2 * 1024 * 1024 + 1];
    for path in [path, "/v1/leases/any/receipt"] {
        server
            .send(&ask("POST", path, &json[..json.len() - 1]), 400, true)
            .await;
        server.send(&ask("POST", path, &json), 413, false).await;
    }
    json.truncate(65);
    let output = "/v1/leases/any/output";
    server
        .send(&ask("PUT", output, &json[..64]), 404, true)
        .await;
    server.send(&ask("PUT", output, &json), 413, false).await;
    for (method, path) in [
        ("POST", "/v1/leases/any/renew"),
        ("POST", "/v1/leases/any/release"),
        ("GET", output),
    ] {
        server.send(&ask(method, path, b""), 404, true).await;
        server.send(&ask(method, path, b"x"), 413, false).await;
    }
}

#[tokio::test]
async fn even_an_internal_error_has_a_signature() {
    let home = guild(4);
    let server = start(&home).await;
    let message = ask(
        "POST",
        "/v1/leases",
        &serde_json::to_vec(&ask_for(&bob(), vec![])).unwrap(),
    );
    let db = home.db();
    db.execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON requests
                      BEGIN SELECT RAISE(FAIL, 'busy'); END",
    )
    .unwrap();
    server.send(&message, 500, true).await;
    db.execute_batch("DROP TRIGGER fail").unwrap();
    server.send(&message, 204, true).await;
}

#[tokio::test]
async fn a_peer_hands_in_a_text_and_members_verify_it() {
    let home = guild_with(4, |config| config.policy.max_output_bytes = 4096);
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("shared", 1));
    let server = start(&home).await;
    let peer = server.peer(AWAY);
    assert_eq!(peer.job(&job).await.unwrap().verified_outputs, None);
    let worker = bob();
    let ask = ask_for(&worker, vec![job.clone()]);
    let lease = peer.request_lease(&ask).await.unwrap().unwrap();
    assert_eq!(lease.job_id, job);
    assert_eq!(lease.max_output_bytes, 4096);
    assert!(peer.request_lease(&ask).await.unwrap().is_none());
    let end = peer.renew_lease(&lease.lease_id).await.unwrap();
    assert!(end >= lease.expires_at);
    let output = text(0, "hello");
    let written = receipt(&worker, &lease, &output, &[]);
    let digest = peer
        .store_output(&lease.lease_id, output.as_bytes().to_vec())
        .await
        .unwrap();
    assert_eq!(digest, written.output_sha256);
    peer.submit_receipt(&written).await.unwrap();
    assert_eq!(peer.account(0).await.unwrap().number, 0);

    for member in &home.members[..2] {
        let client = server.member(member);
        let audit = client.request_lease(&offer()).await.unwrap().unwrap();
        let read = client.output_to_score(&audit.lease_id).await.unwrap();
        assert_eq!(read, output.as_bytes());
        let score = receipt(member, &audit, &output, &FITTING);
        client.submit_receipt(&score).await.unwrap();
    }
    // A lost answer to the receipt cannot cost either side a second payment.
    peer.submit_receipt(&written).await.unwrap();
    let signed = peer.account(0).await.unwrap();
    let (account, entries) = GuildAccount::default()
        .follow(&signed, HOME, AWAY, &server.key)
        .unwrap();
    assert_eq!(account.total_ncu, 1.0);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].lease_id, lease.lease_id);
    assert_eq!(entries[0].outcome, LeaseOutcome::Paid { ncu: 1.0 });
    home.broker.tick(Utc::now()).unwrap();
    let job = server.member(&home.alice).job(&job).await.unwrap();
    assert_eq!(job.shards.audited, 1);
    assert_eq!(job.artifact_sha256.as_ref(), Some(&digest));
    let status = peer.job(&job.job_id).await.unwrap();
    assert_eq!(status.job, job);
    assert_eq!(status.reported_at, None);
    assert_eq!(
        status.verified_outputs,
        Some(vec![VerifiedOutput {
            shard_index: lease.shard_index,
            sha256: digest.clone(),
            size: output.len() as u64,
        }])
    );
    let report = PublicationClaim {
        revision: "a".repeat(40),
        path: "file.jsonl".into(),
        sha256: digest,
    };
    server
        .member(&home.alice)
        .claim_publication(&job.job_id, &report)
        .await
        .unwrap();
    let status = peer.job(&job.job_id).await.unwrap();
    assert_eq!(status.job.escrow.claim, Some(report));
    assert!(status.reported_at.is_some());
}

#[tokio::test]
async fn a_closed_job_can_have_an_empty_list_but_a_private_job_has_none() {
    let home = guild(4);
    let shared = home.submit(&manifest("empty", 1));
    let private = home.submit(&manifest("private", 1).replace("peers = true", "peers = false"));
    home.cancel(&shared, t0());
    home.cancel(&private, t0());
    let server = start(&home).await;
    let peer = server.peer(AWAY);
    assert_eq!(
        peer.job(&shared).await.unwrap().verified_outputs,
        Some(vec![])
    );
    refused(peer.job(&private).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_largest_list_and_report_fit_in_one_signed_answer() {
    let home = guild_with(0, |config| {
        config.policy.max_shards_per_job = 200_000;
        config.policy.overdraft_limit_ncu = -1_000_000.0;
    });
    let server = start(&home).await;
    let owner = server.member(&home.alice);
    let err = owner
        .submit_job(manifest("too-many", 100_001))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("100000 shards"), "{err}");
    let job = owner
        .submit_job(manifest("largest", 100_000))
        .await
        .unwrap();
    // Only the size of the signed status matters here. Let every row name
    // the same maximum-size file. No assembly or model is needed.
    let sha = "f".repeat(64);
    let file = home.config.data_dir.join("outputs").join(&sha);
    let size = hearth_client::api::MAX_OUTPUT_BYTES as u64;
    std::fs::File::create(file).unwrap().set_len(size).unwrap();
    let db = home.db();
    db.execute(
        "UPDATE shards SET phase = 'verified', output_sha256 = ?1",
        [&sha],
    )
    .unwrap();
    db.execute(
        "UPDATE jobs SET closed_at = submitted_at, artifact_sha256 = ?1",
        [&sha],
    )
    .unwrap();
    let mut report = PublicationClaim {
        revision: "a".repeat(40),
        path: String::new(),
        sha256: sha.clone(),
    };
    report.path = "x".repeat((2 << 20) - serde_json::to_vec(&report).unwrap().len());
    owner.claim_publication(&job.job_id, &report).await.unwrap();
    let status = server.peer(AWAY).job(&job.job_id).await.unwrap();
    assert_eq!(status.job.escrow.claim, Some(report));
    let parts = status.verified_outputs.unwrap();
    assert_eq!(parts.len(), 100_000);
    assert!(
        parts
            .iter()
            .enumerate()
            .all(|(i, p)| { p.shard_index == i as u32 && p.size == size && p.sha256 == sha })
    );
}

fn refused<T: std::fmt::Debug>(answer: Result<T, ClientError>, code: StatusCode) {
    let err = answer.unwrap_err();
    assert!(!err.is_transient(), "{err}");
    assert!(
        matches!(err, ClientError::Refused { status, .. } if status == code),
        "{err}"
    );
}

#[tokio::test]
async fn a_peer_only_gets_work_it_asks_for() {
    let home = guild(4);
    home.stay_awake(Utc::now());
    let first = home.submit(&manifest("first", 1));
    let second = home.submit(&manifest("second", 1));
    let secret = home.submit(&manifest("private", 1).replace("peers = true", "peers = false"));
    let server = start(&home).await;
    let peer = server.peer(AWAY);
    let mut ask = ask_for(&bob(), vec![secret]);
    assert!(peer.request_lease(&ask).await.unwrap().is_none());
    ask.jobs.clear();
    assert!(peer.request_lease(&ask).await.unwrap().is_none());
    ask.jobs = vec![first; 1001];
    refused(
        peer.request_lease(&ask).await,
        StatusCode::UNPROCESSABLE_ENTITY,
    );
    ask.jobs = vec![second.clone()];
    ask.rules += 1;
    refused(
        peer.request_lease(&ask).await,
        StatusCode::UNPROCESSABLE_ENTITY,
    );
    ask.rules -= 1;
    ask.max_quoted_ncu = 0.99;
    assert!(peer.request_lease(&ask).await.unwrap().is_none());
    ask.max_quoted_ncu = 1.0;
    let lease = peer.request_lease(&ask).await.unwrap().unwrap();
    assert_eq!(lease.job_id, second);
    peer.release_lease(&lease.lease_id).await.unwrap();
}
