//! A signature is not enough if it contradicts an earlier one.

mod book;
mod home;

use book::Book;
use hearth_core::{AccountError, GuildAccount, LeaseOutcome, SecretKey};
use hearth_daemon::BrokerError;
use home::*;

fn count(home: &Home) -> u32 {
    home.read("SELECT COUNT(*) FROM received_entries")
}

#[test]
fn copies_and_crossing_pages_survive_restarts_and_key_changes() {
    let mut home = guild(0);
    let mut book = Book::new(AWAY);
    let broker = &home.broker;
    assert!(broker.received_account(AWAY).unwrap().is_none());
    let empty = book.page(0);
    broker.follow_account(AWAY, empty.clone(), t0()).unwrap();
    let saved = broker.received_account(AWAY).unwrap().unwrap();
    assert_eq!(saved, (book.key.public_key(), empty));
    book.pay("a", 0.1);
    let early = book.page(0);
    broker.follow_account(AWAY, early.clone(), t0()).unwrap();
    book.add(
        "b",
        LeaseOutcome::Unpaid {
            reason: "late".into(),
        },
    );
    book.add(
        "c",
        LeaseOutcome::Refuted {
            scores: vec![],
            completions: vec![],
        },
    );
    book.pay("d", 0.2);
    let page = book.page(0);
    for _ in 0..2 {
        assert_eq!(
            open(&home.config)
                .follow_account(AWAY, page.clone(), t0())
                .unwrap(),
            book.end
        );
    }
    assert!(matches!(
        broker.follow_account(AWAY, early, t0()),
        Err(BrokerError::Account(AccountError::Behind { .. }))
    ));
    assert_eq!(count(&home), 4);
    let saved = broker.received_account(AWAY).unwrap().unwrap();
    assert_eq!(saved, (book.key.public_key(), book.page(4)));
    let mut config = home.config.peers.remove(0);
    let absent = open(&home.config);
    assert_eq!(absent.received_account(AWAY).unwrap().unwrap(), saved);
    assert!(absent.follow_account(AWAY, page.clone(), t0()).is_err());
    book.key = SecretKey::from_seed([31; 32]);
    config.public_key = book.key.public_key();
    config.closing = true;
    home.config.peers.push(config);
    let rotated = open(&home.config);
    assert!(rotated.follow_account(AWAY, page, t0()).is_err());
    assert!(
        rotated
            .follow_account(AWAY, Book::new(THIRD).page(0), t0())
            .is_err()
    );
    assert_eq!(rotated.received_account(AWAY).unwrap().unwrap(), saved);
    rotated.follow_account(AWAY, book.page(4), t0()).unwrap();
    assert_eq!(
        rotated.received_account(AWAY).unwrap().unwrap(),
        (book.key.public_key(), book.page(4))
    );
    book.pay("e", 1.0);
    rotated.follow_account(AWAY, book.page(4), t0()).unwrap();
    assert_eq!(count(&home), 5);
}

#[test]
fn even_a_peer_with_the_key_cannot_replace_an_entry_or_skip_one() {
    let home = guild(0);
    let mut book = Book::new(AWAY);
    book.pay("a", 1.0);
    let broker = &home.broker;
    broker.follow_account(AWAY, book.page(0), t0()).unwrap();
    let saved = broker.received_account(AWAY).unwrap();
    book.pay("b", 1.0);
    book.pay("c", 2.0);
    let mut changed = book.page(0);
    changed.entries[0].lease_id = "d".into();
    let mut bad_total = book.end.clone();
    bad_total.total_ncu += 1.0;
    let mut rewrite = Book::new(AWAY);
    rewrite.pay("x", 1.0);
    rewrite.pay("b", 1.0);
    let mut fake = book.page(1);
    fake.signature = Book::new(THIRD).page(0).signature;
    for bad in [
        fake,
        changed,
        book.page(2),
        rewrite.page(1),
        bad_total.sign(AWAY, HOME, book.entries.clone(), &book.key),
        book.end.sign(AWAY, THIRD, book.entries.clone(), &book.key),
        book.end.sign(THIRD, HOME, book.entries.clone(), &book.key),
    ] {
        assert!(broker.follow_account(AWAY, bad, t0()).is_err());
        assert_eq!(count(&home), 1);
        assert_eq!(broker.received_account(AWAY).unwrap(), saved);
    }
    broker.follow_account(AWAY, book.page(0), t0()).unwrap();
    assert_eq!(count(&home), 3);
}

#[test]
fn one_decision_per_lease_within_an_account() {
    let home = guild(0);
    let broker = &home.broker;
    let mut book = Book::new(AWAY);
    book.pay("a", 1.0);
    let first = book.page(0);
    book.pay("b", 0.5);
    book.pay("a", 0.5);
    // The core can check the chain but does not have the other pages.
    assert!(
        GuildAccount::default()
            .follow(&book.page(0), AWAY, HOME, &book.key.public_key())
            .is_ok()
    );
    let error = broker.follow_account(AWAY, book.page(0), t0()).unwrap_err();
    assert!(error.to_string().contains("second account entry"));
    assert_eq!(count(&home), 0);
    assert!(broker.received_account(AWAY).unwrap().is_none());
    broker.follow_account(AWAY, first, t0()).unwrap();
    assert!(
        open(&home.config)
            .follow_account(AWAY, book.page(1), t0())
            .is_err()
    );
    assert_eq!(count(&home), 1);
    let mut other = Book::new(THIRD);
    other.pay("a", 0.25);
    broker.follow_account(THIRD, other.page(0), t0()).unwrap();
    assert_eq!(count(&home), 2);
    assert_eq!(broker.peer_status(AWAY).unwrap().owed_ncu, 0.0);
}
