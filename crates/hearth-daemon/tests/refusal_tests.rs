//! Only a signed refusal of this receipt can end the wait for a verdict.

mod book;
mod home;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use book::{Book, lease};
use hearth_client::ClientError;
use hearth_client::auth::{SIGNATURE_HEADER, answer_payload};
use hearth_core::SecretKey;
use hearth_daemon::PeerError;
use home::*;
use tokio::net::TcpListener;

#[tokio::test]
async fn a_refusal_ends_the_wait_but_does_not_release_the_credit() {
    let mut home = guild(0);
    let worker = &home.members[0];
    let job = lease(1, 1.0);
    let id = &job.lease_id;
    let sent = receipt(worker, &job, "done", &[]);
    home.broker
        .hold_foreign_lease(AWAY, &worker.id(), &job, 1.0)
        .unwrap();
    home.broker.record_delivery(AWAY, &sent, t0()).unwrap();

    let reason = r#"{"error":"the lease ended"}"#;
    let replies = VecDeque::from([
        (409, false, reason),
        (204, false, ""),
        (307, true, reason),
        (409, true, "not JSON"),
        (500, true, reason),
        (204, true, ""),
        (409, true, reason),
    ]);
    let replies = Arc::new(Mutex::new(replies));
    let expected = serde_json::to_vec(&sent).unwrap();
    let app = Router::new().route(
        &format!("/v1/leases/{id}/receipt"),
        post(move |headers: HeaderMap, body: Bytes| {
            assert_eq!(body.as_ref(), expected);
            let (status, sign, body) = replies.lock().unwrap().pop_front().unwrap();
            async move {
                let mut response = (StatusCode::from_u16(status).unwrap(), body).into_response();
                if sign {
                    let question = headers[SIGNATURE_HEADER].to_str().unwrap();
                    let payload = answer_payload(question, status, body.as_bytes());
                    let proof = SecretKey::from_seed([10; 32]).sign(&payload);
                    response
                        .headers_mut()
                        .insert(SIGNATURE_HEADER, proof.parse().unwrap());
                }
                response
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    home.config.peers[0].broker = Some(format!("http://{}", listener.local_addr().unwrap()));
    home.config.peers[0].closing = true;
    tokio::spawn(async move { axum::serve(listener, app).await });

    for i in 0..6 {
        let broker = Arc::new(open(&home.config));
        let answer = broker.submit_delivery(AWAY, id).await;
        if i == 5 {
            answer.unwrap();
        } else {
            assert!(answer.unwrap_err().ends_visit());
        }
        assert_eq!(broker.peer_status(AWAY).unwrap().working, 1);
    }
    let broker = Arc::new(open(&home.config));
    assert!(matches!(
        broker.submit_delivery(AWAY, id).await,
        Err(PeerError::Client(ClientError::Refused {
            status: StatusCode::CONFLICT,
            ..
        }))
    ));
    let again = Arc::new(open(&home.config));
    assert_eq!(again.peer_status(AWAY).unwrap().working, 0);
    assert_eq!(
        again.peer_credit(AWAY).unwrap().max_quote(1.0).unwrap(),
        0.0
    );
    assert!(matches!(
        again.submit_delivery(AWAY, id).await,
        Err(PeerError::Account(_))
    ));

    // Even a contradictory peer cannot use its refusal to erase a signed payment.
    let mut book = Book::new(AWAY);
    book.pay(id, 200.0);
    again.follow_account(AWAY, book.page(0), t0()).unwrap();
    assert_eq!(
        again.peer_status(AWAY).unwrap().earnings,
        [(worker.id(), 1.0)]
    );
}
