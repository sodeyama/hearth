//! A closing Guild still owes the work it asked for (RFC-0008 §3).

mod home;
mod wire;

use std::process::Command;

use chrono::Utc;
use hearth_client::api::Lease;
use hearth_client::{ClientError, PeerClient, StatusCode};
use hearth_core::SecretKey;
use hearth_daemon::GuildConfig;
use home::*;
use wire::*;

fn list(home: &Home) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_hearthd"))
        .args(["peer", "list", "--config"])
        .arg(home.dir.path().join("guild.toml"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn configure(home: &mut Home, original: &str, closing: bool) {
    let path = home.dir.path().join("guild.toml");
    let domain = format!("domain = \"{AWAY}\"");
    let settings = format!("{domain}\nmax_open_shards = 1\nclosing = {closing}");
    let text = original.replace(&domain, &settings);
    std::fs::write(&path, text).unwrap();
    home.config = GuildConfig::load(&path).unwrap();
}

#[tokio::test]
async fn closing_preserves_the_lease_and_its_payment() {
    let mut home = guild(4);
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("work", 2));
    let original = std::fs::read_to_string(home.dir.path().join("guild.toml")).unwrap();
    configure(&mut home, &original, false);
    let server = start(&home).await;
    let ask_for_job = ask_for(&bob(), vec![job.clone()]);
    let message = ask(
        "POST",
        "/v1/leases",
        &serde_json::to_vec(&ask_for_job).unwrap(),
    );
    let answer = server.send(&message, 200, true).await;
    let lease: Lease = serde_json::from_str(&answer).unwrap();
    let another = ask_for(&eve(), vec![job.clone()]);
    let limited = server.peer(AWAY).request_lease(&another).await.unwrap_err();
    assert!(matches!(
        limited,
        ClientError::Refused {
            status: StatusCode::CONFLICT,
            ..
        }
    ));
    assert!(limited.to_string().contains("too many open shards"));
    assert_eq!(
        list(&home),
        format!(
            "{AWAY}  open_shards=1/1  cases=0  owed=0 NCU\n{THIRD}  open_shards=0/16  cases=0  owed=0 NCU\n"
        )
    );

    configure(&mut home, &original, true);
    // Lower limits must not change the promises in the lease.
    home.config.policy.max_output_bytes = 32;
    home.config.policy.lease_secs = 30;
    home.config.policy.max_lease_secs = 60;
    let server = start(&home).await;
    let peer = server.peer(AWAY);
    assert_eq!(peer.jobs().await.unwrap()[0].job_id, job);
    assert_eq!(server.send(&message, 200, true).await, answer);
    let end = peer.renew_lease(&lease.lease_id).await.unwrap();
    assert_eq!(end, lease.expires_at);
    let output = text(lease.shard_index, "still here");
    assert!(output.len() > home.config.policy.max_output_bytes);
    peer.store_output(&lease.lease_id, output.as_bytes().to_vec())
        .await
        .unwrap();
    peer.submit_receipt(&receipt(&bob(), &lease, &output, &[]))
        .await
        .unwrap();
    assert!(list(&home).contains("open_shards=1/1  cases=0  owed=0 NCU  CLOSING"));
    for member in &home.members[..2] {
        home.score_at(member, &output, &FITTING, Utc::now());
    }
    assert_eq!(peer.account(0).await.unwrap().total_ncu, 1.0);
    assert!(list(&home).contains("open_shards=0/1  cases=0  owed=1 NCU  CLOSING"));

    // There is room now, and work. Only closing keeps this peer out.
    let err = peer.request_lease(&another).await.unwrap_err();
    assert!(matches!(
        err,
        ClientError::Refused {
            status: StatusCode::CONFLICT,
            ..
        }
    ));
    assert!(err.to_string().contains("closing"));
    let other = server
        .peer(THIRD)
        .request_lease(&ask_for(&zoe(), vec![job]))
        .await
        .unwrap();
    let other = other.unwrap();
    assert_eq!(other.max_output_bytes, 32);
    // Even an increase does not change a lease already granted.
    home.config.policy.max_output_bytes = 1024;
    let server = start(&home).await;
    let third = server.peer(THIRD);
    let too_big = third.store_output(&other.lease_id, vec![0; 33]).await;
    assert!(matches!(
        too_big,
        Err(ClientError::Unproven {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            ..
        })
    ));
    let broker = open(&home.config);
    assert!(
        broker
            .store_output(THIRD, &other.lease_id, &[0; 33], Utc::now())
            .is_err()
    );
    third
        .store_output(&other.lease_id, vec![0; 32])
        .await
        .unwrap();
}

#[tokio::test]
async fn the_account_survives_a_new_key_but_the_old_key_stops_working() {
    let mut home = guild(4);
    home.submit(&manifest("paid", 1));
    let output = home.write(&bob());
    for member in &home.members[..2] {
        home.score(member, &output, &FITTING);
    }
    let server = start(&home).await;
    let before = server.peer(AWAY).account(0).await.unwrap();
    assert_eq!(before.total_ncu, 1.0);

    let mut config = home.config.peers.remove(0);
    let server = start(&home).await;
    let removed = server.peer(AWAY).account(0).await;
    assert!(matches!(
        removed,
        Err(ClientError::Unproven {
            status: StatusCode::UNAUTHORIZED,
            ..
        })
    ));

    let key = SecretKey::from_seed([35; 32]);
    config.public_key = key.public_key();
    home.config.peers.push(config);
    let server = start(&home).await;
    let old = server.peer(AWAY).account(0).await;
    assert!(matches!(
        old,
        Err(ClientError::Unproven {
            status: StatusCode::UNAUTHORIZED,
            ..
        })
    ));
    let url = format!("http://{}", server.address);
    let new = PeerClient::new(&url, HOME, &server.key, AWAY, key).unwrap();
    assert_eq!(new.account(0).await.unwrap(), before);
}

#[test]
fn the_list_shows_whose_case_it_is() {
    let home = guild(4);
    home.submit(&manifest("wrong", 1));
    let output = home.write(&zoe());
    for member in &home.members[..2] {
        home.score(member, &output, &ODD);
    }
    assert_eq!(
        list(&home),
        format!(
            "{AWAY}  open_shards=0/16  cases=0  owed=0 NCU\n{THIRD}  open_shards=0/16  cases=1  owed=0 NCU\n"
        )
    );
}
