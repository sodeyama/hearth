use super::*;

fn count(b: &Broker) -> (u32, u32, u32, u32) {
    b.transact(|db| {
        Ok(db.query_row(
            "SELECT
            (SELECT COUNT(*) FROM managed_fences),
            (SELECT COUNT(*) FROM scoped_bids),
            (SELECT COUNT(*) FROM scoped_waits),
            (SELECT COUNT(*) FROM scoped_choices)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?)
    })
    .unwrap()
}

#[test]
fn disposing_an_empty_poll_is_atomic_and_cannot_spend_the_same_request_twice() {
    let l = Lab::new();
    let b = &l.broker;
    let a = participant(&l, 41);
    let w = participant(&l, 42);
    let first = install(&l, &a, 41, 1);
    let next = install(&l, &w, 42, 2);
    let file = one(&l, &[a, w], 33);
    let x = Rig::new(&l, &l, None, &file, &first, 41, 1);
    let y = Rig::new(&l, &l, None, &file, &next, 42, 2);
    let caps = for_route(&l, &l, &y.route, 2, 12.0);
    let ready = pull(b, &x, &for_route(&l, &l, &x.route, 2, 12.0)).unwrap();
    let ScopedPull::Committed { choice, .. } = ready else {
        panic!()
    };
    assert_eq!(count(b), (1, 1, 0, 1));
    b.transact(|db| {
        db.execute_batch(
            "CREATE TRIGGER reject_wait BEFORE INSERT ON scoped_waits
            BEGIN SELECT RAISE(ABORT,'record unavailable'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(pull(b, &y, &caps).is_err());
    assert_eq!(count(b), (1, 1, 0, 1));
    b.transact(|db| {
        db.execute_batch("DROP TRIGGER reject_wait;")?;
        Ok(())
    })
    .unwrap();
    assert_eq!(pull(b, &y, &caps).unwrap(), ScopedPull::Waiting);
    assert_eq!(count(b), (2, 1, 1, 1));
    let fresh = reopen(b);
    let end = fresh
        .release_scoped(
            &fresh,
            &x.job,
            &x.route,
            &choice.bid,
            &proof(&x, &choice.bid, 1),
        )
        .unwrap();
    assert!(b.acknowledge_scoped_return(&x.job, &end).unwrap());
    assert_eq!(pull(&fresh, &y, &caps).unwrap(), ScopedPull::Waiting);
    let mut crossed = renew(&y, 42, 2);
    crossed.p.request.poll.body.id = y.p.request.poll.body.id.clone();
    crossed.p.request.poll = crossed.p.request.poll.body.sign(&key(102)).unwrap();
    assert!(
        crossed
            .p
            .request
            .current(&next, Utc::now().timestamp_millis())
    );
    assert!(pull(&fresh, &crossed, &caps).is_err());
    assert!(b.poll_managed(&crossed.p.request).is_err());
    assert_eq!(count(b), (2, 1, 1, 1));
    let original = b
        .transact(|db| {
            let raw = db.query_row("SELECT answer FROM scoped_waits", [], |r| {
                r.get::<_, Vec<u8>>(0)
            })?;
            db.execute("UPDATE scoped_waits SET answer=x'7b7d'", [])?;
            Ok(raw)
        })
        .unwrap();
    assert!(pull(b, &y, &caps).is_err());
    let retry = renew(&y, 42, 2);
    assert!(pull(&fresh, &retry, &caps).is_err());
    b.transact(|db| {
        db.execute("UPDATE scoped_waits SET answer=?1", [original])?;
        Ok(())
    })
    .unwrap();
    let attempt = pull(&fresh, &retry, &caps).unwrap();
    let ScopedPull::Committed { choice, .. } = attempt else {
        panic!()
    };
    assert_eq!(choice.choice.body.attempt, 2);
    assert_eq!(count(b), (3, 2, 1, 2));
}
