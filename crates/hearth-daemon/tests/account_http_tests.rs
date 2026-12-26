//! A page proves the account up to its last entry, even when more follow.

mod home;
mod wire;

use std::sync::Arc;

use chrono::Utc;
use hearth_client::PeerClient;
use hearth_core::{GuildAccount, LeaseOutcome};
use hearth_daemon::{Broker, PeerBroker, create_missing_broker_key};
use home::*;
use wire::*;

/// A second broker with its own database, key and member. The Rust client still
/// carries the lease and result between the Guilds.
async fn connect(home: &mut Home) -> (Arc<Broker>, PeerClient) {
    let mut config = home.config.clone();
    config.domain = AWAY.to_string();
    config.data_dir = home.dir.path().join("away");
    let key = create_missing_broker_key(&config.data_dir).unwrap();
    home.config.peers[0].public_key = key.public_key();
    home.broker = open(&home.config);
    let server = start(home).await;
    let url = format!("http://{}", server.address);
    let client = PeerClient::new(&url, HOME, &server.key, AWAY, key).unwrap();
    config.peers[0].domain = HOME.to_string();
    config.peers[0].public_key = server.key;
    config.peers[0].broker = Some(url);
    let away = Arc::new(open(&config));
    away.add_member(bob().identity, t0()).unwrap();
    (away, client)
}

#[tokio::test]
async fn a_peer_credits_its_own_worker_once_after_two_audits() {
    let mut home = guild(4);
    let (away, client) = connect(&mut home).await;
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("shared", 1));
    let worker = bob();
    let mut ask = ask_for(&worker, vec![job]);
    let limit = 1.0;
    ask.max_quoted_ncu = away.peer_credit(HOME).unwrap().max_quote(limit).unwrap();
    let lease = client.request_lease(&ask).await.unwrap().unwrap();
    away.hold_foreign_lease(HOME, &worker.id(), &lease, limit)
        .unwrap();
    let output = text(lease.items_start, "a result");
    let sent = receipt(&worker, &lease, &output, &[]);
    away.record_delivery(HOME, &sent, Utc::now()).unwrap();
    client
        .store_output(&lease.lease_id, output.as_bytes().to_vec())
        .await
        .unwrap();
    away.submit_delivery(HOME, &sent.lease_id).await.unwrap();
    let peer = PeerBroker::new(away.config(), HOME).unwrap();
    let waiting = peer.sync_account(&away).await.unwrap();
    assert_eq!(waiting, GuildAccount::default());
    assert_eq!(
        away.member_status(&worker.id(), t0()).unwrap().balance_ncu,
        0.0
    );
    assert_eq!(away.peer_status(HOME).unwrap().working, 1);
    for member in &home.members[..2] {
        home.score_at(member, &output, &FITTING, Utc::now());
    }
    client.submit_receipt(&sent).await.unwrap();
    let end = peer.sync_account(&away).await.unwrap();
    assert_eq!((end.number, end.total_ncu), (1, 1.0));
    let mut closing = away.config().clone();
    closing.peers[0].closing = true;
    drop(away);
    let again = Arc::new(open(&closing));
    let peer = PeerBroker::new(&closing, HOME).unwrap();
    assert_eq!(peer.sync_account(&again).await.unwrap(), end);
    assert_eq!(
        again.member_status(&worker.id(), t0()).unwrap().balance_ncu,
        1.0
    );
    let status = again.peer_status(HOME).unwrap();
    assert_eq!(status.working, 0);
    assert_eq!(status.earnings, vec![(worker.id(), 1.0)]);
    assert_eq!(
        again.peer_credit(HOME).unwrap().max_quote(limit).unwrap(),
        0.0
    );
    let (_, mut saved) = again.received_account(HOME).unwrap().unwrap();
    saved.entries.push(again.received_entry(HOME, 1).unwrap());
    assert_eq!(home.broker.account_for(AWAY, 0).unwrap(), saved);
}

#[tokio::test]
async fn the_working_broker_saves_even_the_pages_of_unknown_results() {
    let mut home = guild(0);
    let (away, _) = connect(&mut home).await;
    let paid = LeaseOutcome::Paid { ncu: 0.1 };
    let mut outcomes = vec![paid; 2500];
    outcomes[1001] = LeaseOutcome::Refuted {
        scores: vec![],
        completions: (0..650_000).collect(),
    };
    let end = history(&home, outcomes);
    let peer = PeerBroker::new(away.config(), HOME).unwrap();
    assert_eq!(peer.sync_account(&away).await.unwrap(), end);
    let (key, mut saved) = away.received_account(HOME).unwrap().unwrap();
    for number in 1..=end.number {
        saved
            .entries
            .push(away.received_entry(HOME, number).unwrap());
    }
    assert_eq!(
        GuildAccount::default()
            .follow(&saved, HOME, AWAY, &key)
            .unwrap()
            .0,
        end
    );
    assert_eq!(
        away.member_status(&bob().id(), t0()).unwrap().balance_ncu,
        0.0
    );
    assert_eq!(
        away.peer_credit(HOME).unwrap(),
        hearth_core::PeerCredit::default()
    );
}

/// Build a long history without running thousands of jobs.
fn history(home: &Home, outcomes: impl IntoIterator<Item = LeaseOutcome>) -> GuildAccount {
    let mut db = home.db();
    let tx = db.transaction().unwrap();
    let mut account = GuildAccount::default();
    for outcome in outcomes {
        let id = format!("{:032x}", account.number);
        let entry = account.add(&id, outcome).unwrap();
        let json = serde_json::to_string(&entry).unwrap();
        tx.execute(
            "INSERT INTO account_entries (peer, number, lease_id, entry, total_ncu, digest)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                AWAY,
                account.number.cast_signed(),
                id,
                json,
                account.total_ncu,
                account.digest
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    account
}

#[tokio::test]
async fn each_page_is_a_continuation_of_the_last_one() {
    let home = guild(0);
    let end = history(
        &home,
        (1..=2500).map(|n| LeaseOutcome::Paid {
            ncu: f64::from(n) / 4.0,
        }),
    );
    let server = start(&home).await;
    let peer = server.peer(AWAY);
    let mut account = GuildAccount::default();
    for size in [1000, 1000, 500, 0] {
        let signed = peer.account(account.number).await.unwrap();
        assert_eq!(signed.entries.len(), size);
        let (next, new) = account.follow(&signed, HOME, AWAY, &server.key).unwrap();
        assert_eq!(new.len(), size);
        assert_eq!(next.number, account.number + size as u64);
        account = next;
    }
    assert_eq!(account, end);
    for after in [2501, u64::MAX] {
        let signed = peer.account(after).await.unwrap();
        assert!(signed.entries.is_empty());
        assert_eq!(
            account.follow(&signed, HOME, AWAY, &server.key).unwrap().0,
            end
        );
    }
    let other = server.peer(THIRD).account(0).await.unwrap();
    let empty = GuildAccount::default();
    assert_eq!(
        empty.follow(&other, HOME, THIRD, &server.key).unwrap().0,
        empty
    );
    assert!(other.entries.is_empty());
}

#[tokio::test]
async fn large_evidence_neither_floods_a_page_nor_stops_progress() {
    let home = guild(0);
    // Oversized lists stand in for evidence. The last one alone exceeds 4 MiB.
    let evidence = |count| LeaseOutcome::Refuted {
        scores: Vec::new(),
        completions: (0..count).collect(),
    };
    let paid = LeaseOutcome::Paid { ncu: 0.5 };
    let end = history(
        &home,
        [
            evidence(350_000),
            evidence(350_000),
            paid.clone(),
            evidence(650_000),
            paid,
        ],
    );
    let server = start(&home).await;
    let peer = server.peer(AWAY);
    let mut account = GuildAccount::default();
    for number in [1, 3, 4, 5] {
        let signed = peer.account(account.number).await.unwrap();
        assert_eq!(signed.number, number);
        let bytes = serde_json::to_vec(&signed).unwrap().len();
        assert_eq!(bytes > 4 * 1024 * 1024, number == 4);
        let (next, _) = account.follow(&signed, HOME, AWAY, &server.key).unwrap();
        account = next;
    }
    assert_eq!(account, end);
}

#[tokio::test]
async fn only_a_peer_can_ask_and_its_cursor_is_signed() {
    let home = guild(0);
    let server = start(&home).await;
    let path = "/v1/account?after=0";
    let member = &home.alice;
    let request = signed_at(&member.id(), &member.key, "GET", path, b"", Utc::now());
    server.send(&request, 403, false).await;
    server.send(&ask("GET", path, b""), 200, true).await;
    server.send(&ask("GET", path, b"x"), 413, false).await;
    for query in [
        "",
        "?after=",
        "?after=-1",
        "?after=1&after=0",
        "?after=18446744073709551616",
    ] {
        let bad = ask("GET", &format!("/v1/account{query}"), b"");
        server.send(&bad, 400, true).await;
    }
    let mut changed = ask("GET", path, b"");
    changed.bytes["GET /v1/account?after=".len()] = b'1';
    server.send(&changed, 401, false).await;
}
