//! Who may handle a lease, and the largest file that can travel with it.

mod home;
mod wire;

use chrono::Utc;
use hearth_client::api::MAX_OUTPUT_BYTES;
use hearth_client::auth::sha256_hex;
use hearth_client::{ClientError, StatusCode};
use hearth_core::SecretKey;
use home::*;
use wire::*;

#[tokio::test]
async fn knowing_the_lease_and_even_its_receipt_does_not_make_anyone_the_holder() {
    for foreign in [true, false] {
        let home = guild(4);
        home.stay_awake(Utc::now());
        let job = home.submit(&manifest("job", 1));
        let (_, output) = home.write_at(&home.members[0], Utc::now());
        let server = start(&home).await;
        let member = &home.members[1];
        let local = server.member(member);
        let peer = server.peer(AWAY);
        let lease = if foreign {
            peer.request_lease(&ask_for(&bob(), vec![job]))
                .await
                .unwrap()
                .unwrap()
        } else {
            local.request_lease(&offer()).await.unwrap().unwrap()
        };
        let id = &lease.lease_id;
        assert!(lease.output_to_score.is_some());
        let worker = if foreign { bob() } else { member.clone() };
        let score = receipt(&worker, &lease, &output, &FITTING);
        let signed = serde_json::to_vec(&score).unwrap();
        let actions = [
            ("POST", "renew", &b""[..]),
            ("POST", "release", &b""[..]),
            ("GET", "output", &b""[..]),
            ("PUT", "output", output.as_bytes()),
            ("POST", "receipt", &signed),
        ];
        let mut others = vec![(THIRD.to_string(), SecretKey::from_seed([11; 32]), true)];
        if foreign {
            others.push((member.id(), member.key.clone(), false));
        } else {
            others.push((AWAY.to_string(), SecretKey::from_seed([10; 32]), true));
        }
        for (name, key, is_peer) in &others {
            for (method, action, body) in actions {
                let path = format!("/v1/leases/{id}/{action}");
                let message = signed_at(name, key, method, &path, body, Utc::now());
                server.send(&message, 404, *is_peer).await;
            }
        }
        let read = if foreign {
            peer.output_to_score(id).await.unwrap()
        } else {
            local.output_to_score(id).await.unwrap()
        };
        assert_eq!(read, output.as_bytes());
        if foreign {
            peer.submit_receipt(&score).await.unwrap();
        } else {
            local.submit_receipt(&score).await.unwrap();
        }
        // A duplicate is accepted only from the same holder.
        let request = ask("POST", &format!("/v1/leases/{id}/receipt"), &signed);
        server
            .send(&request, if foreign { 204 } else { 404 }, true)
            .await;
    }
}

#[tokio::test]
async fn a_worker_has_to_sign_for_the_guild_that_asked() {
    let home = guild(4);
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("job", 1));
    let server = start(&home).await;
    let peer = server.peer(THIRD);
    // No proof from the worker is needed to ask for the lease.
    let mut worker = bob();
    let lease = peer
        .request_lease(&ask_for(&worker, vec![job]))
        .await
        .unwrap()
        .unwrap();
    let output = text(0, "written");
    peer.store_output(&lease.lease_id, output.as_bytes().to_vec())
        .await
        .unwrap();
    let elsewhere = receipt(&worker, &lease, &output, &[]);
    let wrong_guild = peer.submit_receipt(&elsewhere).await.unwrap_err();
    assert!(matches!(
        wrong_guild,
        ClientError::Refused {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            ..
        }
    ));
    worker.identity.guild_domain = THIRD.to_string();
    let right = receipt(&worker, &lease, &output, &[]);
    let wrong_key = right.clone().signed(&eve().key);
    let forged = peer.submit_receipt(&wrong_key).await.unwrap_err();
    assert!(matches!(
        forged,
        ClientError::Refused {
            status: StatusCode::FORBIDDEN,
            ..
        }
    ));
    peer.submit_receipt(&right).await.unwrap();
}

#[tokio::test]
async fn a_peer_can_upload_and_download_the_largest_output() {
    let home = guild(4);
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("large", 1));
    let server = start(&home).await;
    let peer = server.peer(AWAY);
    let lease = peer
        .request_lease(&ask_for(&bob(), vec![job.clone()]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lease.max_output_bytes, 64 * 1024 * 1024);
    let mut output = text(0, "");
    let at = output.find("\"text\":\"").unwrap() + "\"text\":\"".len();
    output.insert_str(at, &"x".repeat(MAX_OUTPUT_BYTES - output.len()));
    assert_eq!(output.len(), MAX_OUTPUT_BYTES);
    let digest = peer
        .store_output(&lease.lease_id, output.as_bytes().to_vec())
        .await
        .unwrap();
    assert_eq!(digest, sha256_hex(output.as_bytes()));
    peer.release_lease(&lease.lease_id).await.unwrap();

    // A member writes the same file, which the other peer may now score.
    let member = &home.members[0];
    let writer = server.member(member);
    let lease = writer.request_lease(&offer()).await.unwrap().unwrap();
    let written = receipt(member, &lease, &output, &[]);
    writer
        .store_output(&lease.lease_id, output.into_bytes())
        .await
        .unwrap();
    writer.submit_receipt(&written).await.unwrap();
    home.broker.tick(Utc::now()).unwrap();
    let peer = server.peer(THIRD);
    let score = peer
        .request_lease(&ask_for(&zoe(), vec![job]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(score.output_to_score.as_ref(), Some(&digest));
    let read = peer.output_to_score(&score.lease_id).await.unwrap();
    assert_eq!(read.len(), MAX_OUTPUT_BYTES);
    assert_eq!(sha256_hex(&read), digest);

    // The signature covers the digest on record. A damaged file cannot pass.
    std::fs::write(home.config.data_dir.join("outputs").join(digest), b"short").unwrap();
    let error = peer.output_to_score(&score.lease_id).await.unwrap_err();
    assert!(matches!(error, ClientError::Unproven { .. }));
}
