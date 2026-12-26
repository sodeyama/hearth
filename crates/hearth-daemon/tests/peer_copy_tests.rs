//! Copies on the way to a broker, including a caller that vanishes (RFC-0002 §7.1).

mod home;
mod wire;

use std::time::Duration;

use chrono::Utc;
use hearth_client::api::{Lease, Renewal};
use hearth_core::SecretKey;
use home::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{sleep, timeout};
use wire::*;

/// One copy breaks off halfway. Another arrives first but loses its answer.
/// The sender and a third party both try the same bytes after that.
async fn copies(server: &Server, message: &Message, status: u16) -> String {
    let mut partial = server.connect().await;
    partial
        .write_all(&message.bytes[..message.bytes.len() / 2])
        .await
        .unwrap();
    drop(partial);

    let mut first = server.connect().await;
    first.write_all(&message.bytes).await.unwrap();
    let mut start = [0; 1];
    timeout(Duration::from_secs(10), first.read_exact(&mut start))
        .await
        .unwrap()
        .unwrap();
    drop(first);
    let answer = server.send(message, status, true).await;
    let again = server.send(message, status, true).await;
    assert_eq!(again, answer);
    answer
}

#[tokio::test]
async fn the_first_copy_gets_no_second_lease_or_payment() {
    let home = guild(4);
    home.stay_awake(Utc::now());
    let server = start(&home).await;
    let job = home.submit(&manifest("work", 3));
    let request = serde_json::to_vec(&ask_for(&bob(), vec![job])).unwrap();
    let grant = ask("POST", "/v1/leases?nonce=1", &request);
    let answer = copies(&server, &grant, 200).await;
    let lease: Lease = serde_json::from_str(&answer).unwrap();
    let path = format!("/v1/leases/{}", lease.lease_id);
    let renew = ask("POST", &format!("{path}/renew"), b"");
    let renewed: Renewal = serde_json::from_str(&copies(&server, &renew, 200).await).unwrap();
    sleep(Duration::from_millis(15)).await;
    let again: Renewal = serde_json::from_str(&server.send(&renew, 200, true).await).unwrap();
    assert_eq!(again, renewed);
    let output = text(lease.items_start, "work");
    let upload = ask("PUT", &format!("{path}/output"), output.as_bytes());
    copies(&server, &upload, 200).await;
    let receipt = receipt(&bob(), &lease, &output, &[]);
    let hand_in = ask(
        "POST",
        &format!("{path}/receipt"),
        &serde_json::to_vec(&receipt).unwrap(),
    );
    copies(&server, &hand_in, 204).await;
    server.send(&renew, 409, false).await;
    // An upload is repeatable while the lease runs. A refusal after that
    // changes neither the receipt nor the payment.
    server.send(&upload, 409, true).await;
    for member in &home.members[..2] {
        home.score_at(member, &output, &FITTING, Utc::now());
    }
    let server = start(&home).await;
    server.send(&hand_in, 204, true).await;
    assert_eq!(server.send(&grant, 200, true).await, answer);
    assert_eq!(server.peer(AWAY).account(0).await.unwrap().entries.len(), 1);
    assert_eq!(
        home.read::<u32>("SELECT count(*) FROM leases WHERE worker_key IS NOT NULL"),
        1
    );
}

#[tokio::test]
async fn a_copy_preserves_no_work_and_cannot_prove_a_refusal() {
    let home = guild(4);
    home.stay_awake(Utc::now());
    let server = start(&home).await;
    let job = home.submit(&manifest("work", 1));
    let mut terms = ask_for(&bob(), vec![job]);
    let bytes = serde_json::to_vec(&terms).unwrap();
    let take = ask("POST", "/v1/leases?nonce=1", &bytes);
    let lease: Lease = serde_json::from_str(&server.send(&take, 200, true).await).unwrap();
    let waiting = ask("POST", "/v1/leases?nonce=2", &bytes);
    copies(&server, &waiting, 204).await;
    let path = format!("/v1/leases/{}/release", lease.lease_id);
    let release = ask("POST", &path, b"");
    // Keep one copy open and let the other finish first.
    let mut slow = server.connect().await;
    let (head, tail) = release.bytes.split_at(release.bytes.len() - 1);
    slow.write_all(head).await.unwrap();
    server.send(&release, 204, true).await;
    slow.write_all(tail).await.unwrap();
    server.read(slow, &release, 409, false).await;
    server.send(&release, 409, false).await;
    server
        .send(&ask("POST", &format!("{path}?again"), b""), 409, true)
        .await;
    assert_eq!(
        home.read::<u32>("SELECT count(*) FROM leases WHERE state = 'released'"),
        1
    );
    server.send(&waiting, 204, true).await;
    let fresh = ask("POST", "/v1/leases?nonce=3", &bytes);
    server.send(&fresh, 200, true).await;

    terms.rules = 0;
    let bad = ask("POST", "/v1/leases", &serde_json::to_vec(&terms).unwrap());
    server.send(&bad, 422, true).await;
    server.send(&bad, 409, false).await;
}

#[tokio::test]
async fn a_peer_cannot_spend_a_members_allowance_for_early_requests() {
    let home = guild(4);
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("work", 1));
    let server = start(&home).await;
    let db = home.db();
    let hour = (Utc::now() + chrono::Duration::hours(1)).timestamp_millis();
    db.execute(
        "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 9999)
         INSERT INTO requests (sha256, signed_at, early_from) SELECT i, ?1, ?2 FROM n",
        (hour, AWAY),
    )
    .unwrap();
    let key = SecretKey::from_seed([10; 32]);
    let path = "/v1/leases";
    let body = serde_json::to_vec(&ask_for(&bob(), vec![job])).unwrap();
    let future = Utc::now() + chrono::Duration::seconds(63);
    let early = signed_at(AWAY, &key, "POST", path, &body, future);
    server.send(&early, 401, false).await;
    let extra = signed_at(AWAY, &key, "POST", "/v1/leases?extra", &body, future);
    server.send(&extra, 401, false).await;
    let member = &home.members[0];
    let offer = serde_json::to_vec(&offer()).unwrap();
    let theirs = signed_at(&member.id(), &member.key, "POST", path, &offer, future);
    server.send(&theirs, 401, false).await;
    let count = |name: &str| -> u32 {
        db.query_row(
            "SELECT count(*) FROM requests WHERE early_from = ?1",
            [name],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(count(AWAY), 10_000);
    assert_eq!(count(&member.id()), 1);

    sleep(Duration::from_millis(3_200)).await;
    let server = start(&home).await;
    server.send(&early, 409, false).await;
    server.send(&theirs, 409, false).await;
    // Beyond the documented limit the same request really can succeed.
    server.send(&extra, 200, true).await;
}

#[test]
fn only_the_headers_of_an_output_or_receipt_have_to_arrive_in_time() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(slow_uploads());
}

async fn slow_uploads() {
    let home = guild(4);
    home.stay_awake(Utc::now());
    home.submit(&manifest("work", 2));
    let first = home.lend(&bob(), Utc::now()).unwrap();
    let second = home.lend(&eve(), Utc::now()).unwrap();
    let output = text(second.items_start, "second");
    home.broker
        .store_output(AWAY, &second.lease_id, output.as_bytes(), Utc::now())
        .unwrap();
    let receipt = receipt(&eve(), &second, &output, &[]);
    let server = start(&home).await;
    let key = SecretKey::from_seed([10; 32]);
    let old = Utc::now() - chrono::Duration::seconds(57);
    let upload = signed_at(
        AWAY,
        &key,
        "PUT",
        &format!("/v1/leases/{}/output", first.lease_id),
        text(first.items_start, "first").as_bytes(),
        old,
    );
    let submit = signed_at(
        AWAY,
        &key,
        "POST",
        &format!("/v1/leases/{}/receipt", second.lease_id),
        &serde_json::to_vec(&receipt).unwrap(),
        old,
    );

    // Hold up the lookup of the upload limit as well as the last byte of each body.
    let (release, wait) = std::sync::mpsc::channel();
    let busy = tokio::task::spawn_blocking(move || wait.recv_timeout(Duration::from_secs(15)));
    let mut put = server.connect().await;
    let mut post = server.connect().await;
    let (head, last) = upload.bytes.split_at(upload.bytes.len() - 1);
    let (other, end) = submit.bytes.split_at(submit.bytes.len() - 1);
    put.write_all(head).await.unwrap();
    post.write_all(other).await.unwrap();
    sleep(Duration::from_millis(3_200)).await;
    put.write_all(last).await.unwrap();
    post.write_all(end).await.unwrap();
    release.send(()).unwrap();
    busy.await.unwrap().unwrap();
    server.read(put, &upload, 200, true).await;
    server.read(post, &submit, 204, true).await;
    server.send(&upload, 401, false).await;
    server.send(&submit, 401, false).await;
}

#[tokio::test]
async fn a_slow_lease_request_gets_no_signed_refusal() {
    let home = guild(4);
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("work", 1));
    let server = start(&home).await;
    let path = "/v1/leases";
    let body = serde_json::to_vec(&ask_for(&bob(), vec![job])).unwrap();
    let key = SecretKey::from_seed([10; 32]);
    let old = Utc::now() - chrono::Duration::seconds(57);
    let message = signed_at(AWAY, &key, "POST", path, &body, old);
    let mut stream = server.connect().await;
    let (head, last) = message.bytes.split_at(message.bytes.len() - 1);
    stream.write_all(head).await.unwrap();
    sleep(Duration::from_millis(3_200)).await;
    stream.write_all(last).await.unwrap();
    server.read(stream, &message, 403, false).await;
    server.send(&message, 401, false).await;
    server.send(&ask("POST", path, &body), 200, true).await;
}
