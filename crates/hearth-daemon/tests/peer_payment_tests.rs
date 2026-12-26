//! Members earn the local quote exactly once. A peer cannot name the payee.

mod book;
mod home;

use book::{Book, lease};
use chrono::Duration;
use hearth_core::LeaseOutcome;
use home::*;

fn delivered(home: &Home, peer: &str, id: u32, worker: &Node, quote: f64) -> String {
    let job = lease(id, quote);
    home.broker
        .hold_foreign_lease(peer, &worker.id(), &job, 10.0)
        .unwrap();
    home.broker
        .record_delivery(peer, &receipt(worker, &job, "work", &[]), t0())
        .unwrap();
    job.lease_id
}

fn balance(home: &Home, worker: &Node) -> f64 {
    home.broker
        .member_status(&worker.id(), t0())
        .unwrap()
        .balance_ncu
}

#[test]
fn a_signed_amount_neither_sets_the_wage_nor_restores_the_limit() {
    let home = guild(0);
    let broker = &home.broker;
    let [a, b, c, d] = &home.members;
    let mut book = Book::new(AWAY);
    book.pay(&delivered(&home, AWAY, 1, a, 2.0), 0.01);
    book.pay(&delivered(&home, AWAY, 2, b, 0.5), 8000.0);
    book.add(
        &delivered(&home, AWAY, 3, c, 1.5),
        LeaseOutcome::Unpaid {
            reason: "late".into(),
        },
    );
    book.add(
        &delivered(&home, AWAY, 4, d, 1.0),
        LeaseOutcome::Refuted {
            scores: vec![],
            completions: vec![],
        },
    );
    book.pay("never seen", 1.0);
    let before = broker.peer_credit(AWAY).unwrap();
    assert_eq!(before.max_quote(10.0).unwrap(), 5.0);
    assert_eq!(
        broker.follow_account(AWAY, book.page(0), t0()).unwrap(),
        book.end
    );
    let later = t0() + Duration::days(30);
    open(&home.config)
        .follow_account(AWAY, book.page(0), later)
        .unwrap();
    assert_eq!(balance(&home, a), 2.0);
    assert_eq!(balance(&home, b), 0.5);
    assert_eq!(balance(&home, c), 0.0);
    assert_eq!(balance(&home, d), 0.0);
    assert_eq!(
        broker.member_status(&a.id(), later).unwrap().balance_ncu,
        1.0
    );
    assert_eq!(broker.member_status(&d.id(), later).unwrap().open_cases, 0);
    assert_eq!(broker.peer_credit(AWAY).unwrap(), before);
    assert_eq!(broker.peer_status(AWAY).unwrap().owed_ncu, 0.0);
    book.pay(&delivered(&home, AWAY, 5, a, 1.0), 1.0);
    broker.follow_account(AWAY, book.page(2), later).unwrap();
    assert_eq!(
        broker.member_status(&a.id(), later).unwrap().balance_ncu,
        2.0
    );
}

#[test]
fn a_payment_cannot_be_banked_for_a_later_delivery() {
    let home = guild(0);
    let broker = &home.broker;
    let worker = &home.alice;
    let reserve = |id| broker.hold_foreign_lease(AWAY, &worker.id(), &lease(id, 1.0), 10.0);
    reserve(1).unwrap();
    reserve(2).unwrap();
    broker
        .return_foreign_lease(AWAY, &lease(2, 1.0).lease_id)
        .unwrap();
    let mut book = Book::new(AWAY);
    for i in [1, 2, 3] {
        book.pay(&lease(i, 1.0).lease_id, 1.0);
    }
    broker.follow_account(AWAY, book.page(0), t0()).unwrap();
    assert_eq!(balance(&home, worker), 0.0);
    assert_eq!(broker.peer_credit(AWAY).unwrap().held_ncu, 1.0);
    assert!(reserve(3).is_err());
    for id in [1, 2] {
        let sent = receipt(worker, &lease(id, 1.0), "work", &[]);
        assert!(broker.record_delivery(AWAY, &sent, t0()).is_err());
    }
    let mut other = Book::new(THIRD);
    other.pay(&delivered(&home, THIRD, 3, worker, 2.0), 1.0);
    broker.follow_account(AWAY, book.page(0), t0()).unwrap();
    assert_eq!(balance(&home, worker), 0.0);
    broker.follow_account(THIRD, other.page(0), t0()).unwrap();
    assert_eq!(balance(&home, worker), 2.0);
}

#[test]
fn payments_from_different_peers_must_fit_the_same_balance() {
    for (first, second) in [(1e308, 1e308), (2_f64.powi(53), 1.0)] {
        let home = sleeping_guild(|config| config.policy.max_ncu_per_shard = f64::MAX);
        let worker = &home.members[0];
        let broker = &home.broker;
        let second_id = 2;
        for (peer, amount, id) in [(AWAY, first, 1), (THIRD, second, second_id)] {
            let job = lease(id, amount);
            broker
                .hold_foreign_lease(peer, &worker.id(), &job, f64::MAX)
                .unwrap();
            broker
                .record_delivery(peer, &receipt(worker, &job, "work", &[]), t0())
                .unwrap();
            let mut book = Book::new(peer);
            book.pay(&job.lease_id, 1.0);
            let result = broker.follow_account(peer, book.page(0), t0());
            assert_eq!(result.is_ok(), peer == AWAY);
            assert_eq!(balance(&home, worker), first);
        }
        assert!(broker.received_account(THIRD).unwrap().is_none());
        assert_eq!(broker.peer_status(THIRD).unwrap().working, 1);
        assert_eq!(broker.peer_status(AWAY).unwrap().working, 0);
        // Once the first payment decays, the second fits and the same page can pay it.
        if second == 1.0 {
            let later = t0() + Duration::days(30);
            let mut book = Book::new(THIRD);
            book.pay(&lease(second_id, second).lease_id, 1.0);
            broker.follow_account(THIRD, book.page(0), later).unwrap();
            assert_eq!(
                broker
                    .member_status(&worker.id(), later)
                    .unwrap()
                    .balance_ncu,
                first / 2.0 + second
            );
        }
    }
}

#[test]
fn the_whole_page_and_all_its_payments_commit_together() {
    let home = guild(0);
    let broker = &home.broker;
    let worker = &home.alice;
    let mut book = Book::new(AWAY);
    let id = delivered(&home, AWAY, 1, worker, 2.0);
    book.pay(&id, 2.0);
    let first = book.page(0);
    book.pay(&id, 1.0);
    assert!(broker.follow_account(AWAY, book.page(0), t0()).is_err());
    assert_eq!(balance(&home, worker), 0.0);
    // A crash at the last write cannot leave the worker paid without the proof.
    home.db()
        .execute_batch(
            "CREATE TRIGGER stop BEFORE INSERT ON received_accounts
        BEGIN SELECT RAISE(ABORT, 'no space'); END;",
        )
        .unwrap();
    assert!(broker.follow_account(AWAY, first.clone(), t0()).is_err());
    assert_eq!(balance(&home, worker), 0.0);
    assert_eq!(home.read::<u32>("SELECT COUNT(*) FROM received_entries"), 0);
    assert_eq!(
        home.read::<String>("SELECT state FROM borrowed_leases"),
        "delivered"
    );
    home.db().execute_batch("DROP TRIGGER stop").unwrap();

    let a = open(&home.config);
    let b = open(&home.config);
    let start = std::sync::Barrier::new(2);
    let receive = |reader: &hearth_daemon::Broker| {
        start.wait();
        reader.follow_account(AWAY, first.clone(), t0()).unwrap()
    };
    std::thread::scope(|s| {
        let one = s.spawn(|| receive(&a));
        let two = receive(&b);
        assert_eq!(one.join().unwrap(), two);
    });
    assert_eq!(balance(&home, worker), 2.0);
    assert_eq!(home.read::<u32>("SELECT COUNT(*) FROM received_entries"), 1);
    assert_eq!(
        home.read::<String>("SELECT state FROM borrowed_leases"),
        "paid"
    );
}
