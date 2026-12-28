mod home;
mod wire;

use chrono::{Duration, Utc};
use hearth_client::{
    control::Reporter,
    device::{
        Command, OwnerReply, OwnerRequest, Pairing, Report, ReportReply, Response, Scope, Target,
    },
};
use hearth_core::SecretKey;
use hearth_daemon::{broker_key, router};
use home::{AWAY, Home, guild, open};
use std::sync::Arc;
use tokio::{io::AsyncWriteExt, net::TcpListener};
use wire::{Message, Server, signed_at};

const OWNER: &str = "/v1/devices/owner?nonce=0123456789abcdef";
const REPORT: &str = "/v1/devices/report?nonce=0123456789abcdef";

async fn start(h: &Home) -> Server {
    let broker = open(&h.config).with_device_control().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = router(Arc::new(broker));
    tokio::spawn(async move { axum::serve(listener, app).await });
    Server {
        address,
        key: broker_key(&h.config.data_dir).unwrap().public_key(),
    }
}
fn proof(h: &Home, s: &Server, key: &SecretKey, id: u8) -> Pairing {
    Pairing::issue(
        &h.alice.id(),
        &s.key,
        Target {
            id: format!("{id:032x}"),
            generation: 1,
        },
        &format!("{id:032x}"),
        key,
        Utc::now().timestamp() - 10,
    )
    .unwrap()
}
fn ask(h: &Home, s: &Server, command: Command) -> Message {
    let body = serde_json::to_vec(&OwnerRequest {
        version: 1,
        broker_key: s.key.clone(),
        command,
    })
    .unwrap();
    signed_at(
        &h.alice.id(),
        &h.alice.key,
        "POST",
        OWNER,
        &body,
        Utc::now(),
    )
}
fn confirm(h: &Home, s: &Server, p: &Pairing) -> Message {
    ask(
        h,
        s,
        Command::Confirm {
            pairing: Box::new(p.clone()),
        },
    )
}
fn post(s: &Server, p: &Pairing, key: &SecretKey, sequence: u32, closed_through: u32) -> Message {
    let body = Report {
        version: 1,
        broker_key: s.key.clone(),
        target: p.target.clone(),
        sequence,
        closed_through,
        challenge: None,
        recover: false,
    };
    signed_at(
        &p.target.caller(),
        key,
        "POST",
        REPORT,
        &serde_json::to_vec(&body).unwrap(),
        Utc::now(),
    )
}

#[tokio::test]
async fn private_traffic_limits_precede_the_registry_lookup() {
    let h = guild(0);
    let s = start(&h).await;
    let key = SecretKey::from_seed([51; 32]);
    let p = proof(&h, &s, &key, 9);
    let other = SecretKey::from_seed([53; 32]);
    for stage in 0..3 {
        let request = |length| {
            signed_at(
                &p.target.caller(),
                &other,
                "POST",
                REPORT,
                &vec![b' '; length],
                Utc::now(),
            )
        };
        s.send(&request(16 * 1024 + 1), 413, false).await;
        s.send(&request(16 * 1024), 401, false).await;
        if stage == 0 {
            s.send(&confirm(&h, &s, &p), 200, true).await;
        }
        if stage == 1 {
            s.send(
                &ask(
                    &h,
                    &s,
                    Command::Revoke {
                        target: p.target.clone(),
                    },
                ),
                200,
                true,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn a_device_can_neither_enroll_itself_nor_impersonate_another_or_a_member() {
    let h = guild(0);
    let s = start(&h).await;
    let key = SecretKey::from_seed([52; 32]);
    let p = proof(&h, &s, &key, 1);
    let register = confirm(&h, &s, &p);
    let disabled = wire::start(&h).await;
    disabled.send(&register, 404, false).await;
    let as_device = post(&s, &p, &key, 1, 0);
    s.send(&as_device, 401, false).await;
    let owner = OwnerRequest {
        version: 1,
        broker_key: s.key.clone(),
        command: Command::List,
    };
    let list = serde_json::to_vec(&owner).unwrap();
    let sign = |caller: &str, k: &SecretKey, body: &[u8]| {
        signed_at(caller, k, "POST", OWNER, body, Utc::now())
    };
    s.send(
        &sign(AWAY, &SecretKey::from_seed([10; 32]), &list),
        401,
        false,
    )
    .await;
    s.send(&sign(&h.alice.id(), &key, &list), 401, false).await;
    s.send(
        &sign(&h.alice.id(), &h.alice.key, &vec![b' '; 16 * 1024 + 1]),
        413,
        false,
    )
    .await;
    let mut cut = s.connect().await;
    cut.write_all(&register.bytes).await.unwrap();
    drop(cut);
    let data = s.send(&register, 200, true).await;
    let registered: OwnerReply = serde_json::from_str(&data).unwrap();
    let repeat: OwnerReply = serde_json::from_str(&s.send(&register, 200, true).await).unwrap();
    assert_eq!(registered.data, repeat.data);
    assert!(registered.observed_at_ms > 0 && repeat.observed_at_ms > 0);
    assert_eq!(h.read::<u32>("SELECT COUNT(*) FROM owner_devices"), 1);
    let other = SecretKey::from_seed([53; 32]);
    let second = proof(&h, &s, &other, 2);
    s.send(&confirm(&h, &s, &second), 200, true).await;
    s.send(&sign(&p.target.caller(), &key, &list), 401, false)
        .await;
    let lease = signed_at(
        &p.target.caller(),
        &key,
        "POST",
        "/v1/leases",
        b"{}",
        Utc::now(),
    );
    s.send(&lease, 401, false).await;
    s.send(&post(&s, &p, &other, 1, 0), 401, false).await;
    let body = Report {
        version: 1,
        broker_key: s.key.clone(),
        target: second.target.clone(),
        sequence: 1,
        closed_through: 0,
        challenge: None,
        recover: false,
    };
    let moved = signed_at(
        &p.target.caller(),
        &key,
        "POST",
        REPORT,
        &serde_json::to_vec(&body).unwrap(),
        Utc::now(),
    );
    s.send(&moved, 401, false).await;
    assert_eq!(
        h.read::<u32>("SELECT COUNT(*) FROM owner_devices WHERE last_seen_s IS NOT NULL"),
        0
    );
    s.send(&post(&s, &p, &key, 2, 0), 200, true).await;
    assert_eq!(
        h.read::<u32>("SELECT COUNT(*) FROM owner_devices WHERE last_seen_s IS NOT NULL"),
        1
    );
}

#[tokio::test]
async fn a_stale_or_replayed_report_cannot_confirm_a_new_stop_or_a_different_target() {
    let h = guild(0);
    let s = start(&h).await;
    let key = SecretKey::from_seed([60; 32]);
    let other = SecretKey::from_seed([61; 32]);
    let p = proof(&h, &s, &key, 1);
    let second = proof(&h, &s, &other, 2);
    for doc in [&p, &second] {
        s.send(&confirm(&h, &s, doc), 200, true).await;
    }
    let bytes = serde_json::to_vec(&Report {
        version: 1,
        broker_key: s.key.clone(),
        target: p.target.clone(),
        sequence: 1,
        closed_through: 0,
        challenge: None,
        recover: false,
    })
    .unwrap();
    let old = signed_at(
        &p.target.caller(),
        &key,
        "POST",
        REPORT,
        &bytes,
        Utc::now() - Duration::seconds(47),
    );
    s.send(&old, 403, true).await;
    let first = post(&s, &p, &key, 1, 0);
    s.send(&first, 200, true).await;
    s.send(&old, 403, false).await;
    let ahead = post(&s, &p, &key, 2, 1);
    let presigned = post(&s, &p, &key, 3, 2);
    s.send(&ahead, 403, true).await;
    let stop = ask(
        &h,
        &s,
        Command::Stop {
            request_id: "1".repeat(32),
            scope: Scope::One {
                target: p.target.clone(),
            },
        },
    );
    s.send(&stop, 200, true).await;
    let stored = || {
        h.db()
            .query_row(
                "SELECT signer,uri,signed_ms,body,signature FROM stop_proofs",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Vec<u8>>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                },
            )
            .unwrap()
    };
    let evidence = stored();
    let (signer, path, ms, body, signature) = &evidence;
    assert_eq!(signer, &h.alice.key.public_key());
    assert_eq!(path, OWNER);
    let payload =
        hearth_client::auth::request_payload(home::HOME, &h.alice.id(), "POST", path, *ms, body);
    hearth_core::verify_signature(signer, &payload, signature).unwrap();
    s.send(
        &ask(
            &h,
            &s,
            Command::Stop {
                request_id: "1".repeat(32),
                scope: Scope::One {
                    target: p.target.clone(),
                },
            },
        ),
        200,
        true,
    )
    .await;
    assert_eq!(stored(), evidence);
    s.send(&ahead, 403, false).await;
    let copy: ReportReply = serde_json::from_str(&s.send(&first, 200, true).await).unwrap();
    assert_eq!(copy.stop_revision, 1);
    let first_token = copy.challenge.unwrap();
    let stable: ReportReply = serde_json::from_str(&s.send(&first, 200, true).await).unwrap();
    assert_eq!(stable.challenge.as_ref(), Some(&first_token));
    let all = ask(
        &h,
        &s,
        Command::Stop {
            request_id: "2".repeat(32),
            scope: Scope::All,
        },
    );
    s.send(&all, 200, true).await;
    s.send(&post(&s, &second, &other, 1, 1), 403, true).await;
    s.send(&presigned, 403, true).await;
    assert_eq!(
        h.read::<u32>("SELECT SUM(closed_through) FROM owner_devices"),
        0
    );
    let url = format!("http://{}", s.address);
    let reporter = Reporter::new(&url, &p, key.clone()).unwrap();
    let second_reporter = Reporter::new(&url, &second, other.clone()).unwrap();
    let second_token = second_reporter
        .report(1, 0)
        .await
        .unwrap()
        .challenge
        .unwrap();
    assert!(
        reporter
            .report_with(2, 2, Some(&first_token))
            .await
            .is_err()
    );
    assert!(
        reporter
            .report_with(2, 2, Some(&second_token))
            .await
            .is_err()
    );
    assert!(
        reporter
            .report_with(2, 1, Some("ed25519:invalid"))
            .await
            .is_err()
    );
    assert_eq!(
        h.read::<u32>("SELECT SUM(closed_through) FROM owner_devices"),
        0
    );
    let intermediate = reporter
        .report_with(2, 1, Some(&first_token))
        .await
        .unwrap();
    assert_eq!(intermediate.stop_revision, 2);
    assert_eq!(
        h.read::<u32>("SELECT SUM(closed_through) FROM owner_devices"),
        1
    );
    s.send(&first, 403, false).await;
    let reply = reporter.report(3, 1).await.unwrap();
    assert_eq!(reply.challenge, intermediate.challenge);
    assert_eq!(reply.stop_revision, 2);
    assert_ne!(reply.challenge.as_ref().unwrap(), &first_token);
    reporter
        .report_with(4, reply.stop_revision, reply.challenge.as_deref())
        .await
        .unwrap();
    s.send(&presigned, 403, false).await;
    assert!(reporter.report(3, 2).await.is_err());
    assert!(reporter.report(5, 0).await.is_err());
    assert!(reporter.recover(5, 3).await.is_err());
    assert!(second_reporter.recover(2, 2).await.is_err());
    let again = reporter.recover(5, 0).await.unwrap();
    assert_eq!(again.challenge, reply.challenge);
    assert_eq!(
        h.read::<u32>("SELECT SUM(closed_through) FROM owner_devices"),
        2
    );
    assert!(reporter.report(6, 0).await.is_err());
    reporter
        .report_with(6, 2, again.challenge.as_deref())
        .await
        .unwrap();
    let status: OwnerReply = serde_json::from_str(&s.send(&stop, 200, true).await).unwrap();
    let Response::Stop {
        revision, targets, ..
    } = status.data
    else {
        panic!()
    };
    assert_eq!(revision, 1);
    assert_eq!(targets[0].closed_through, 2);
    s.send(
        &ask(
            &h,
            &s,
            Command::Revoke {
                target: p.target.clone(),
            },
        ),
        200,
        true,
    )
    .await;
    assert!(reporter.report(7, 2).await.unwrap().revoked);
    let copy: ReportReply = serde_json::from_str(&s.send(&first, 200, true).await).unwrap();
    assert!(copy.revoked && copy.challenge.is_none());
    assert_eq!(
        h.read::<u32>("SELECT MAX(report_sequence) FROM owner_devices"),
        6
    );
    assert_eq!(
        h.read::<u32>("SELECT SUM(closed_through) FROM owner_devices"),
        2
    );
}
