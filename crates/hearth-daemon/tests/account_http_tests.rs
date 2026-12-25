//! A page proves the account up to its last entry, even when more follow.

mod home;
mod wire;

use chrono::Utc;
use hearth_core::{GuildAccount, LeaseOutcome};
use home::*;
use wire::*;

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
