//! No promise rests on an answer that the client could not check (RFC-0008 §4.4).

mod home;

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Uri, header};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use futures_util::{StreamExt, stream};
use hearth_client::api::{Lease, Renewal, StoredOutput};
use hearth_client::auth::{SIGNATURE_HEADER, answer_payload};
use hearth_client::{ClientError, PeerClient, StatusCode};
use hearth_core::{GuildAccount, SecretKey};
use home::*;
use tokio::net::TcpListener;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Lease,
    Renew,
    Release,
    Upload,
    Download,
    Receipt,
    Account,
    Job,
}

impl Call {
    async fn send(self, peer: &PeerClient, lease: &Lease) -> Result<(), ClientError> {
        let id = &lease.lease_id;
        match self {
            Self::Lease => {
                peer.request_lease(&ask_for(&bob(), vec![lease.job_id.clone()]))
                    .await?;
            }
            Self::Renew => {
                peer.renew_lease(id).await?;
            }
            Self::Release => peer.release_lease(id).await?,
            Self::Upload => {
                peer.store_output(id, b"text".to_vec()).await?;
            }
            Self::Download => {
                peer.output_to_score(id).await?;
            }
            Self::Receipt => {
                peer.submit_receipt(&receipt(&bob(), lease, "text", &[]))
                    .await?
            }
            Self::Job => {
                peer.job(&lease.job_id).await?;
            }
            Self::Account => {
                peer.account(0).await?;
            }
        }
        Ok(())
    }

    fn success(self, lease: &Lease, key: &SecretKey) -> (StatusCode, Vec<u8>) {
        let body = match self {
            Self::Job => {
                let home = guild(4);
                let id = home.submit(&manifest("job", 1));
                serde_json::to_vec(&home.broker.job_status(&id).unwrap())
            }
            Self::Lease => serde_json::to_vec(lease),
            Self::Renew => serde_json::to_vec(&Renewal {
                expires_at: Utc::now(),
            }),
            Self::Release | Self::Receipt => return (StatusCode::NO_CONTENT, vec![]),
            Self::Upload => serde_json::to_vec(&StoredOutput {
                sha256: "a".repeat(64),
            }),
            Self::Download => return (StatusCode::OK, b"text".to_vec()),
            Self::Account => {
                serde_json::to_vec(&GuildAccount::default().sign(HOME, AWAY, vec![], key))
            }
        };
        (StatusCode::OK, body.unwrap())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reply {
    Success,
    NoWork,
    Refusal,
    Redirect,
    SignedRedirect,
    TooLong,
    Broken,
    OtherRequest,
    OtherStatus,
    OtherBody,
    Unreadable,
    Signed,
    SignedRefusal,
    UnreadableRefusal,
    ServerError,
    Slow,
}

fn signed(key: &SecretKey, question: &str, status: StatusCode, body: &[u8]) -> String {
    key.sign(&answer_payload(question, status.as_u16(), body))
}

async fn answer(
    call: Call,
    reply: Reply,
    headers: HeaderMap,
    lease: &Lease,
    key: &SecretKey,
) -> Response {
    let question = headers[SIGNATURE_HEADER].to_str().unwrap();
    let (status, body) = call.success(lease, key);
    let refused = br#"{"error":"too late"}"#;
    let no = StatusCode::FORBIDDEN;
    let proof = match reply {
        Reply::Success => return (status, body).into_response(),
        Reply::NoWork => return StatusCode::NO_CONTENT.into_response(),
        Reply::Refusal => return (no, refused.as_slice()).into_response(),
        Reply::Redirect => {
            return (
                StatusCode::TEMPORARY_REDIRECT,
                [(header::LOCATION, "/elsewhere")],
            )
                .into_response();
        }
        Reply::SignedRedirect => {
            let code = StatusCode::SEE_OTHER;
            // Even a readable explanation does not turn a redirect into a refusal.
            let signature = signed(key, question, code, refused);
            return (
                code,
                [
                    ("location", "/elsewhere".to_owned()),
                    (SIGNATURE_HEADER, signature),
                ],
                refused.as_slice(),
            )
                .into_response();
        }
        Reply::TooLong => {
            let chunk = Bytes::from(vec![0; 1 << 20]);
            let limit = if call == Call::Download { 64 } else { 16 };
            let chunks = std::iter::repeat_n(chunk, limit).chain([Bytes::from_static(b"x")]);
            return Body::from_stream(stream::iter(chunks.map(Ok::<_, io::Error>))).into_response();
        }
        Reply::Broken => {
            let first = stream::once(async { Ok(Bytes::from_static(b"partial")) });
            let last = stream::once(async {
                tokio::time::sleep(Duration::from_millis(60)).await;
                Err(io::Error::other("cut short"))
            });
            return Body::from_stream(first.chain(last)).into_response();
        }
        Reply::Unreadable => {
            // Downloads have no JSON to decode. A partial response is not the file.
            let code = if call == Call::Download {
                StatusCode::PARTIAL_CONTENT
            } else {
                StatusCode::OK
            };
            let body = b"{";
            let proof = signed(key, question, code, body);
            return (code, [(SIGNATURE_HEADER, proof)], body.as_slice()).into_response();
        }
        Reply::OtherRequest => signed(key, "old", status, &body),
        Reply::OtherStatus => signed(key, question, no, &body),
        Reply::OtherBody => signed(key, question, status, b"other"),
        Reply::UnreadableRefusal => {
            let body = b"{";
            let proof = signed(key, question, no, body);
            return (no, [(SIGNATURE_HEADER, proof)], body.as_slice()).into_response();
        }
        Reply::SignedRefusal | Reply::ServerError => {
            let code = if reply == Reply::ServerError {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                no
            };
            let signature = signed(key, question, code, refused);
            return (code, [(SIGNATURE_HEADER, signature)], refused.as_slice()).into_response();
        }
        Reply::Signed | Reply::Slow => {
            if reply == Reply::Slow {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            signed(key, question, status, &body)
        }
    };
    (status, [(SIGNATURE_HEADER, proof)], body).into_response()
}

type Nonces = Arc<Mutex<BTreeSet<String>>>;

async fn client(call: Call, reply: Reply, lease: Lease, nonces: Nonces) -> PeerClient {
    let key = SecretKey::from_seed([50; 32]);
    let public = key.public_key();
    let respond = async move |uri: Uri, headers: HeaderMap| {
        assert_ne!(uri.path(), "/elsewhere");
        if call == Call::Lease {
            let nonce = uri.query().unwrap().strip_prefix("nonce=").unwrap();
            assert_eq!(nonce.len(), 16);
            assert!(nonces.lock().unwrap().insert(nonce.to_string()));
        }
        answer(call, reply, headers, &lease, &key).await
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(respond);
    tokio::spawn(async move { axum::serve(listener, app).await });
    PeerClient::new(&url, HOME, &public, AWAY, SecretKey::from_seed([10; 32])).unwrap()
}

fn example() -> Lease {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    home.lend(&bob(), t0()).unwrap()
}

#[tokio::test]
async fn a_peer_only_decides_with_a_signed_answer() {
    let lease = example();
    let nonces = Nonces::default();
    for call in [
        Call::Lease,
        Call::Renew,
        Call::Release,
        Call::Upload,
        Call::Download,
        Call::Receipt,
        Call::Account,
        Call::Job,
    ] {
        for reply in [
            Reply::Success,
            Reply::NoWork,
            Reply::Refusal,
            Reply::Redirect,
            Reply::SignedRedirect,
            Reply::TooLong,
            Reply::Broken,
            Reply::OtherRequest,
            Reply::OtherStatus,
            Reply::OtherBody,
            Reply::Unreadable,
            Reply::Signed,
            Reply::SignedRefusal,
            Reply::UnreadableRefusal,
            Reply::ServerError,
        ] {
            let peer = client(call, reply, lease.clone(), nonces.clone()).await;
            let result = call.send(&peer, &lease).await;
            if reply == Reply::Signed {
                result.unwrap();
                continue;
            }
            let err = result.expect_err("no unsigned success");
            let context = format!("{call:?} {reply:?}: {err}");
            assert_eq!(
                err.is_transient(),
                reply != Reply::SignedRefusal,
                "{context}"
            );
            match reply {
                Reply::Unreadable | Reply::UnreadableRefusal | Reply::SignedRedirect => {
                    assert!(matches!(err, ClientError::InvalidAnswer(_)), "{context}")
                }
                Reply::SignedRefusal | Reply::ServerError => {
                    assert!(matches!(err, ClientError::Refused { .. }), "{context}");
                }
                _ => {
                    let ClientError::Unproven { status, message } = err else {
                        panic!("{context}");
                    };
                    match reply {
                        Reply::Redirect => assert_eq!(status, StatusCode::TEMPORARY_REDIRECT),
                        Reply::TooLong => assert!(message.contains("too long"), "{context}"),
                        Reply::Broken => assert!(message.contains("cannot read"), "{context}"),
                        _ => {}
                    }
                }
            }
        }
    }
    assert_eq!(nonces.lock().unwrap().len(), 15);
}

#[tokio::test]
async fn an_output_gets_more_time_than_a_message() {
    let lease = example();
    for call in [Call::Renew, Call::Download, Call::Upload] {
        let peer = client(call, Reply::Slow, lease.clone(), Nonces::default())
            .await
            .max_time(Duration::from_millis(200));
        let result = call.send(&peer, &lease).await;
        if call == Call::Renew {
            assert!(matches!(result, Err(ClientError::Transport(_))));
        } else {
            result.unwrap();
        }
    }
}
