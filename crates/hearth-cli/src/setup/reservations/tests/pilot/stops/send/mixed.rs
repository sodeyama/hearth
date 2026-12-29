use super::*;

#[tokio::test]
async fn a_pending_stop_goes_first_but_cannot_block_recovery_of_an_earlier_receipt() {
    let mut lab = Pilot::open(2).await;
    let original = super::super::super::gate::lost_acceptance(&mut lab).await;
    let grant = &original.body.grant;
    let t = Trial::after(lab, 1, 2).await;
    assert_ne!(&t.handback.body.grant, grant);
    assert!(t.save(0, &t.events[0].1).unwrap());
    t.intake().await;
    t.check(0, 1, 0);
    let cfg = t.lab.home.config().clone();
    let id = t.events[0].0.barrier().request.clone();
    t.finish.send(()).unwrap();
    t.server.await.unwrap();
    drop((t.book, t.lab.home, t.request, t.reply, t.events, t.lab.plan));
    let home = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let node = &t.lab.nodes[0];
    let host = &node.consent.host;
    let mut book = Book::open(&node.local).unwrap();
    let counts = || home.managed_stop_counts(&host.owner, &id).unwrap().1;
    assert_eq!(book.awaiting_ack().unwrap(), vec![grant.clone()]);
    let waiting = |book: &Book| {
        book.db
            .query_row("SELECT turns,sent FROM stop_outbox", [], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
            .unwrap()
    };
    assert_eq!(waiting(&book), (1, 0));
    book.db
        .execute_batch(
            "CREATE TEMP TRIGGER check_turn BEFORE UPDATE OF receipt ON writing_outbox
        WHEN NOT EXISTS(SELECT 1 FROM stop_outbox WHERE turns=2 AND sent=0)
        BEGIN SELECT RAISE(ABORT,'stop observation must be tried first'); END;",
        )
        .unwrap();
    let result = book.retry_delivery(&node.local, &home, host, grant).await;
    assert!(result.stop.is_err());
    assert_eq!(result.writing.unwrap().as_ref(), Some(&original));
    assert_eq!(waiting(&book), (2, 0));
    assert!(book.awaiting_ack().unwrap().is_empty());
    assert_eq!(counts().execution_confirmed, 0);
    assert_eq!(counts().handback_confirmed, 0);
    drop(book);
    let surrender = Surrender {
        grant: t.handback.body.grant.clone(),
        handback: t.handback.body.reference(),
        issued: now(),
    }
    .sign(&key(node.n + 10))
    .unwrap();
    assert!(home.reconcile_own(&t.handback, Some(&surrender)).unwrap());
    let mut book = Book::open(&node.local).unwrap();
    let result = book.retry_delivery(&node.local, &home, host, grant).await;
    assert_eq!(result.stop, Ok(Some(true)));
    assert!(result.writing.unwrap().is_none());
    assert_eq!(counts().execution_confirmed, 1);
    assert_eq!(counts().handback_confirmed, 1);
    let last = book.retry_delivery(&node.local, &home, host, grant).await;
    assert_eq!(last.stop, Ok(None));
    assert!(last.writing.unwrap().is_none());
    assert!(book.outstanding().unwrap().is_none());
    assert_eq!(counts().execution_confirmed, 1);
    let state = Connection::open_with_flags(
        home.config().data_dir.join("guild.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let totals: (u32, u32, u32) = state
        .query_row(
            "SELECT
        (SELECT count(*) FROM managed_receipts WHERE audit='waiting'),
        (SELECT count(*) FROM managed_attempts WHERE state='surrendered'),
        (SELECT count(*) FROM managed_attempts WHERE returned_ms IS NULL)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(totals, (1, 1, 0));
}
