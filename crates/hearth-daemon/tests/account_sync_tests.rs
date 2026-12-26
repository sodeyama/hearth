//! A peer can sign the HTTP answer and still send an unusable account.

mod book;
mod home;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::response::IntoResponse;
use axum::routing::get;
use book::Book;
use hearth_client::auth::{SIGNATURE_HEADER, answer_payload};
use hearth_core::{SecretKey, SignedAccount};
use hearth_daemon::{GuildConfig, PeerBroker, PeerError};
use home::*;
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::time::timeout;

enum Reply {
    Signed(SignedAccount),
    Unsigned(SignedAccount),
    Interrupted,
}

async fn serve(home: &mut Home, replies: Vec<Reply>) -> Arc<Mutex<Vec<String>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let paths = Arc::clone(&seen);
    let replies = Arc::new(Mutex::new(VecDeque::from(replies)));
    let app = Router::new().route(
        "/v1/account",
        get(move |req: Request| {
            let reply = replies.lock().unwrap().pop_front();
            paths
                .lock()
                .unwrap()
                .push(req.uri().query().unwrap().to_string());
            async move {
                let signed = matches!(reply, Some(Reply::Signed(_)));
                let account = match reply {
                    Some(Reply::Signed(page) | Reply::Unsigned(page)) => page,
                    Some(Reply::Interrupted) => {
                        let broken = futures_util::stream::iter([
                            Ok::<_, std::io::Error>("partial"),
                            Err(std::io::Error::other("disconnected")),
                        ]);
                        return Body::from_stream(broken).into_response();
                    }
                    None => return "no further pages".into_response(),
                };
                let body = serde_json::to_vec(&account).unwrap();
                if !signed {
                    return body.into_response();
                }
                let question = req.headers()[SIGNATURE_HEADER].to_str().unwrap();
                let key = SecretKey::from_seed([10; 32]);
                let signature = key.sign(&answer_payload(question, 200, &body));
                ([(SIGNATURE_HEADER, signature)], body).into_response()
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let path = home.dir.path().join("guild.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let domain = format!("domain = \"{AWAY}\"");
    let local = format!("{domain}\nbroker = \"http://{address}\"\nclosing = true");
    std::fs::write(&path, text.replace(&domain, &local)).unwrap();
    home.config = GuildConfig::load(&path).unwrap();
    seen
}

async fn sync(home: &Home, success: bool) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hearthd"));
    cmd.args(["peer", "sync", AWAY, "--config"])
        .arg(home.dir.path().join("guild.toml"))
        .env("TOKIO_WORKER_THREADS", "2")
        .kill_on_drop(true);
    let result = timeout(Duration::from_secs(15), cmd.output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.status.success(), success, "{result:?}");
    String::from_utf8(if success {
        result.stdout
    } else {
        result.stderr
    })
    .unwrap()
}

#[tokio::test]
async fn keep_the_first_page_on_disconnect_and_resume_through_the_last_empty_one() {
    let mut home = guild(0);
    let mut book = Book::new(AWAY);
    book.pay("one", 0.5);
    let first = book.page(0);
    book.pay("two", 0.5);
    let second = book.page(1);
    let paths = serve(
        &mut home,
        vec![
            Reply::Signed(first.clone()),
            Reply::Interrupted,
            Reply::Signed(second.clone()),
            Reply::Signed(book.page(2)),
            Reply::Signed(first),
            Reply::Signed(book.page(2)),
        ],
    )
    .await;
    sync(&home, false).await;
    assert_eq!(
        home.broker
            .received_account(AWAY)
            .unwrap()
            .unwrap()
            .1
            .number,
        1
    );
    assert_eq!(
        sync(&home, true).await,
        format!("{AWAY}  account=2  promised_by_peer=1 NCU\n")
    );
    assert!(sync(&home, false).await.contains("ends with entry 1"));
    assert_eq!(
        home.broker.received_account(AWAY).unwrap().unwrap().1,
        book.page(2)
    );
    sync(&home, true).await;
    assert_eq!(
        *paths.lock().unwrap(),
        [
            "after=0", "after=1", "after=1", "after=2", "after=2", "after=2"
        ]
    );
}

#[tokio::test]
async fn an_incomplete_replay_cannot_pass_for_the_end_of_the_account() {
    let mut home = guild(0);
    let mut book = Book::new(AWAY);
    book.pay("first", 1.0);
    book.pay("second", 1.0);
    let mut short = book.page(0);
    short.entries.pop();
    let paths = serve(
        &mut home,
        vec![
            Reply::Signed(book.page(0)),
            Reply::Signed(short),
            Reply::Signed(book.page(2)),
        ],
    )
    .await;
    assert!(sync(&home, false).await.contains("entry 2"));
    sync(&home, true).await;
    assert_eq!(*paths.lock().unwrap(), ["after=0", "after=2", "after=2"]);
}

#[tokio::test]
async fn both_signatures_are_needed_and_an_answer_cannot_print_control_characters() {
    let mut home = guild(0);
    let mut book = Book::new(AWAY);
    book.pay("one", 1.0);
    let page = book.page(0);
    let mut fake = page.clone();
    fake.signature.clear();
    let mut changed = page.clone();
    changed.entries[0].lease_id = "other".into();
    let mut unsafe_name = page.clone();
    unsafe_name.debtor = format!("\u{1b}[2J\n{}", "a".repeat(2000));
    let paths = serve(
        &mut home,
        vec![
            Reply::Unsigned(page.clone()),
            Reply::Signed(fake),
            Reply::Signed(changed),
            Reply::Signed(unsafe_name),
            Reply::Signed(page),
            Reply::Signed(book.page(1)),
        ],
    )
    .await;
    for _ in 0..4 {
        let reason = sync(&home, false).await;
        assert!(reason.len() < 650, "{reason}");
        assert!(!reason.contains('\u{1b}'));
        assert_eq!(reason.lines().count(), 1);
        assert!(home.broker.received_account(AWAY).unwrap().is_none());
    }
    sync(&home, true).await;
    assert_eq!(
        *paths.lock().unwrap(),
        [
            "after=0", "after=0", "after=0", "after=0", "after=0", "after=1"
        ]
    );
}

#[tokio::test]
async fn an_endless_account_cannot_fill_the_disk_in_one_visit() {
    let mut home = guild(0);
    let mut book = Book::new(AWAY);
    book.pay("first", 1.0);
    let first = book.page(0);
    book.pay("second", 2.0);
    let second = book.page(1);
    let last = book.page(2);
    let size = |page: &SignedAccount| serde_json::to_vec(page).unwrap().len();
    let short = size(&first) + size(&second) - 1;
    let exact = size(&second) + size(&last);
    let paths = serve(
        &mut home,
        vec![
            Reply::Signed(first),
            Reply::Signed(second.clone()),
            Reply::Signed(second),
            Reply::Signed(last),
        ],
    )
    .await;
    let broker = Arc::new(open(&home.config));
    let visit = |bytes| {
        PeerBroker::new(broker.config(), AWAY)
            .unwrap()
            .max_account_bytes(bytes)
    };
    let err = visit(short).sync_account(&broker).await.unwrap_err();
    assert!(matches!(err, PeerError::AccountLimit));
    assert!(err.ends_visit());
    assert_eq!(broker.received_account(AWAY).unwrap().unwrap().1.number, 1);
    assert_eq!(visit(exact).sync_account(&broker).await.unwrap(), book.end);
    assert_eq!(
        *paths.lock().unwrap(),
        ["after=0", "after=1", "after=1", "after=2"]
    );
}

#[tokio::test]
async fn a_visit_has_an_end_even_when_the_peer_has_more_to_say() {
    let mut home = guild(0);
    let mut book = Book::new(AWAY);
    for number in 1..=1001 {
        book.pay(&number.to_string(), 1.0);
    }
    let paths = serve(&mut home, vec![Reply::Signed(book.page(0))]).await;
    let broker = Arc::new(open(&home.config));
    let peer = PeerBroker::new(broker.config(), AWAY)
        .unwrap()
        .max_visit(Duration::ZERO);
    assert!(matches!(
        peer.sync_account(&broker).await,
        Err(PeerError::TooLong)
    ));
    assert!(paths.lock().unwrap().is_empty());
    let err = sync(&home, false).await;
    assert!(err.contains("more than 1000"), "{err}");
    assert!(broker.received_account(AWAY).unwrap().is_none());
}
