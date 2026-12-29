use super::*;

async fn pending(n: u8) -> Trial {
    let t = Trial::new(n).await;
    for (i, (_, proof)) in t.events.iter().enumerate() {
        assert!(t.save(i, proof).unwrap());
    }
    t.intake().await;
    t.surrender();
    t
}

#[tokio::test]
async fn a_new_stop_cannot_be_acknowledged_after_revocation_but_a_saved_acceptance_can() {
    let t = pending(2).await;
    let first = &t.events[0];
    let pin = &first.0.barrier().host;
    let home = &t.lab.home;
    assert!(
        home.record_managed_stop(pin, &first.0.barrier().request, &first.1)
            .unwrap()
    );
    let user = Credentials::new("github:alice", "home.example", key(2));
    OwnerClient::new(&t.url, &pin.owner.guild.key, user)
        .unwrap()
        .send(Command::Revoke {
            target: pin.device.target.clone(),
        })
        .await
        .unwrap();
    assert_eq!(t.send(), Ok(Some(false)));
    assert!(t.send().is_err());
    t.check(0, 1, 1);
    t.check(1, 1, 0);
    assert!(t.send().is_err());
    t.close().await;
}

#[tokio::test]
async fn delayed_reports_cannot_change_a_new_hold_and_invalid_bytes_do_not_block_the_next_stop() {
    let t = pending(2).await;
    let db = &t.book.db;
    let first = t.events[0].0.barrier().digest().unwrap();
    let original = db
        .query_row(
            "SELECT record FROM stop_outbox WHERE barrier=?1",
            [&first],
            |r| r.get::<_, String>(0),
        )
        .unwrap();
    db.execute(
        "UPDATE stop_outbox SET record=record||' ' WHERE barrier=?1",
        [&first],
    )
    .unwrap();
    assert!(t.send().is_err());
    assert_eq!(t.send(), Ok(Some(true)));
    t.check(0, 1, 0);
    t.check(1, 1, 1);
    db.execute(
        "UPDATE stop_outbox SET record=?1 WHERE barrier=?2",
        params![original, first],
    )
    .unwrap();
    let receipt = db
        .query_row("SELECT returned FROM holds", [], |r| r.get::<_, String>(0))
        .unwrap();
    db.execute("UPDATE holds SET returned='{}'", []).unwrap();
    assert!(t.send().is_err());
    db.execute("UPDATE holds SET returned=?1", [receipt])
        .unwrap();
    let mut src = t.lab.nodes[0].local.clone();
    let mut next = src.observed.unwrap();
    next.ticket = [98; 16];
    next.epoch += 1;
    src.observed = Some(next);
    let mut fresh = Book::open(&src).unwrap();
    let _live = fresh.reserve(next.holder, next, BUDGET, &src).unwrap();
    let pin = &t.lab.nodes[0].consent.host;
    assert_eq!(fresh.forward_stop(&src, &t.lab.home, pin), Ok(Some(true)));
    assert_eq!(fresh.outstanding().unwrap(), Some(next));
    assert_eq!(t.send(), Ok(None));
    t.check(0, 1, 1);
    t.close().await;
}

#[tokio::test]
async fn racing_owners_of_the_same_outbox_can_only_confirm_one_home_report() {
    let t = pending(1).await;
    let node = &t.lab.nodes[0];
    let one = Book::open(&node.local).unwrap();
    let two = Book::open(&node.local).unwrap();
    let gate = std::sync::Barrier::new(2);
    let home = t.lab.home.clone();
    let pin = &node.consent.host;
    let local = &node.local;
    let send = |book: Book| {
        gate.wait();
        book.forward_stop(local, &home, pin)
    };
    let (a, b) = std::thread::scope(|s| {
        let worker = s.spawn(|| send(one));
        let result = send(two);
        (worker.join().unwrap(), result)
    });
    let retry = t.send().unwrap();
    assert!(
        [a, b, Ok(retry)]
            .into_iter()
            .filter(|x| *x == Ok(Some(true)))
            .count()
            <= 1
    );
    t.check(0, 1, 1);
    assert_eq!(t.send(), Ok(None));
    assert_eq!(
        t.book
            .db
            .query_row("SELECT count(*) FROM stop_outbox WHERE sent=1", [], |r| r
                .get::<_, i64>(
                0
            ))
            .unwrap(),
        1
    );
    t.close().await;
}
