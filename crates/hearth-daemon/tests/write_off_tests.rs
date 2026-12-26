//! An operator can forgive a debt but cannot change what either Guild signed.

mod book;
mod home;

use std::process::Command;

use book::{Book, lease};
use home::*;

fn cli(home: &Home, args: &[&str], success: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_hearthd"))
        .arg("peer")
        .args(args)
        .arg("--config")
        .arg(home.dir.path().join("guild.toml"))
        .output()
        .unwrap();
    assert_eq!(result.status.success(), success, "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn only_deliveries_not_already_offset_can_be_written_off() {
    let home = guild(4);
    let broker = &home.broker;
    // Our Guild already owes the peer one.
    home.submit(&manifest("theirs", 1));
    let work = home.write(&bob());
    for auditor in &home.members[..2] {
        home.score(auditor, &work, &FITTING);
    }
    let our_account = broker.account_for(AWAY, 0).unwrap();
    assert_eq!(our_account.total_ncu, 1.0);

    let mut book = Book::new(AWAY);
    let [a, b, c, _] = &home.members;
    for (id, worker) in [(1, a), (2, b), (3, b), (4, c)] {
        let job = lease(id, 1.0);
        broker
            .hold_foreign_lease(AWAY, &worker.id(), &job, 3.0)
            .unwrap();
        if id < 4 {
            broker
                .record_delivery(AWAY, &receipt(worker, &job, "ours", &[]), t0())
                .unwrap();
            book.pay(&job.lease_id, 10.0);
        }
    }
    assert_eq!(
        broker.peer_credit(AWAY).unwrap().max_quote(3.0).unwrap(),
        0.0
    );
    let status = broker.peer_status(AWAY).unwrap();
    assert_eq!(status.working, 4);
    assert!(status.earnings.is_empty());
    broker.follow_account(AWAY, book.page(0), t0()).unwrap();
    let their_account = broker.received_account(AWAY).unwrap();
    let balances = || {
        home.members
            .each_ref()
            .map(|m| broker.member_status(&m.id(), t0()).unwrap().balance_ncu)
    };
    let before = balances();
    let write_off = |n, ok| cli(&home, &["write-off", AWAY, n], ok);
    for bad in ["0", "-1", "NaN", "inf", "2.01"] {
        write_off(bad, false);
    }
    cli(&home, &["write-off", THIRD, "0.5"], false);
    cli(&home, &["write-off", "unknown.example", "0.5"], false);
    assert_eq!(
        write_off("1.25", true),
        format!("{AWAY}  written_off=1.25 NCU\n")
    );
    write_off("1.0", false);
    assert_eq!(
        broker.peer_credit(AWAY).unwrap().max_quote(3.0).unwrap(),
        1.25
    );
    assert_eq!(
        write_off("0.75", true),
        format!("{AWAY}  written_off=2 NCU\n")
    );
    assert_eq!(our_account, broker.account_for(AWAY, 0).unwrap());
    assert_eq!(their_account, broker.received_account(AWAY).unwrap());
    assert_eq!(before, balances());
    assert_eq!(broker.peer_credit(THIRD).unwrap().written_off_ncu, 0.0);
    let listing = cli(&home, &["list"], true);
    assert!(listing.contains("owed=1 NCU\n  account=3  promised_by_peer=30 NCU"));
    assert!(listing.contains("working=1  held=1 NCU  delivered=3 NCU  written_off=2 NCU"));
    assert!(listing.contains(&format!("{}  earned=1 NCU", a.id())));
    assert!(listing.contains(&format!("{}  earned=2 NCU", b.id())));
    assert!(!listing.contains(&c.id()));
}
