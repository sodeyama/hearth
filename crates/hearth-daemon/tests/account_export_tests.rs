//! An offline copy must still prove the whole account after a peering ends.

mod book;
mod home;

use std::process::Command;

use book::Book;
use hearth_core::{GuildAccount, LeaseOutcome, SignedAccount};
use home::*;

#[test]
fn an_operator_can_show_the_peer_what_it_signed() {
    let home = guild(0);
    let path = home.dir.path().join("guild.toml");
    let export = || {
        Command::new(env!("CARGO_BIN_EXE_hearthd"))
            .args(["peer", "account", AWAY, "--config"])
            .arg(&path)
            .output()
            .unwrap()
    };
    assert!(!export().status.success());

    let mut book = Book::new(AWAY);
    book.pay("first", 0.1);
    home.broker
        .follow_account(AWAY, book.page(0), t0())
        .unwrap();
    book.add(
        "second",
        LeaseOutcome::Unpaid {
            reason: "\n\u{1b}[2J\r\u{9b} 👋\u{2028}late".into(),
        },
    );
    let score = receipt(&home.alice, &book::lease(4, 1.0), "the score", &FITTING);
    book.add(
        "third",
        LeaseOutcome::Refuted {
            scores: vec![score],
            completions: vec![3, 8],
        },
    );
    book.pay("fourth", 0.2);
    home.broker
        .follow_account(AWAY, book.page(1), t0())
        .unwrap();

    let key = home.config.data_dir.join("broker.key");
    std::fs::rename(&key, key.with_extension("lost")).unwrap();
    assert!(hearth_daemon::Broker::open(home.config.clone()).is_err());
    let mut db = home.db();
    let writer = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let without_key = export();
    assert!(without_key.status.success(), "{without_key:?}");
    assert!(!key.exists());
    writer.rollback().unwrap();

    let config = std::fs::read_to_string(&path).unwrap();
    let (without_peers, _) = config.split_once("[[peers]]").unwrap();
    std::fs::write(&path, without_peers).unwrap();
    let result = export();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, without_key.stdout);
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(text.bytes().all(|b| b == b'\n' || (32..=126).contains(&b)));
    let mut lines = text.lines();
    let header: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    let key = header["public_key"].as_str().unwrap();
    assert_eq!(key, book.key.public_key());
    let mut saved: SignedAccount = serde_json::from_value(header["account"].clone()).unwrap();
    assert!(saved.entries.is_empty());
    for line in lines {
        saved.entries.push(serde_json::from_str(line).unwrap());
    }
    assert_eq!(saved, book.page(0));
    assert_eq!(
        GuildAccount::default()
            .follow(&saved, AWAY, HOME, key)
            .unwrap()
            .0,
        book.end
    );
}
