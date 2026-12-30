use super::*;

fn barrier(mut r: Rig, value: u32) -> Rig {
    let p = &mut r.p;
    p.machine.body.local_barrier = value;
    p.machine = p.machine.body.clone().sign(&key(42)).unwrap();
    r.machine = p.machine.body.reference();
    p.offer.body.policy = r.machine.clone();
    p.offer.body.local_barrier = value;
    p.offer = p.offer.body.clone().sign(&key(102)).unwrap();
    let request = &mut p.request;
    request.hold.body.offer = p.offer.body.reference();
    request.hold = request.hold.body.clone().sign(&key(122)).unwrap();
    request.poll.body.hold = request.hold.body.reference();
    request.poll.body.offer = request.hold.body.offer.clone();
    request.poll = request.poll.body.clone().sign(&key(102)).unwrap();
    r
}

#[test]
fn a_waiting_poll_is_not_an_assignment_but_preserves_the_local_stop_floor() {
    use hearth_client::device::{Command, OwnerRequest, Response, Scope};
    let l = Lab::new();
    let b = &l.broker;
    let writers = [participant(&l, 41), participant(&l, 42)];
    let first = install(&l, &writers[0], 41, 1);
    let second = install(&l, &writers[1], 42, 2);
    let s = one(&l, &writers, 41);
    let r = Rig::new(&l, &l, None, &s, &first, 41, 1);
    let y = barrier(Rig::new(&l, &l, None, &s, &second, 42, 2), 7);
    let caps = for_route(&l, &l, &y.route, 3, 12.0);
    let to_wait = |db: &Broker, r: &Rig| {
        let local = || {
            let mut v = r.local()?;
            v.local_barrier = r.p.offer.body.local_barrier;
            Some(v)
        };
        db.pull_scoped_trial(db, &r.offer(&local), &caps)
    };
    assert!(matches!(
        pull(b, &r, &for_route(&l, &l, &r.route, 3, 12.0)).unwrap(),
        ScopedPull::Committed { .. }
    ));
    assert_eq!(to_wait(b, &y).unwrap(), ScopedPull::Waiting);
    let fresh = reopen(b);
    let lower = barrier(renew(&y, 42, 2), 6);
    assert!(to_wait(&fresh, &lower).is_err());
    assert_eq!(count(b), (2, 1, 1, 1));
    let next = barrier(renew(&y, 42, 2), 8);
    assert_eq!(to_wait(&fresh, &next).unwrap(), ScopedPull::Waiting);
    assert_eq!(count(b), (3, 1, 2, 1));
    let now = Utc::now();
    let id = id(125);
    let body = OwnerRequest {
        version: 1,
        broker_key: writers[1].guild.key.clone(),
        command: Command::Stop {
            request_id: id.clone(),
            scope: Scope::All,
        },
    };
    let request = crate::SignedRequest {
        signed_at: now,
        sha256: hearth_client::auth::sha256_hex(&serde_json::to_vec(&body).unwrap()),
    };
    let Response::Stop { targets, .. } = b
        .owner_control(&writers[1].member, &request, &body, now)
        .unwrap()
        .data
    else {
        panic!()
    };
    assert_eq!(targets.len(), 1);
    let (captured, floor, _) = fresh.managed_stop_barrier(&second, &id).unwrap();
    assert_eq!(floor, 8);
    assert!(captured.grant.is_empty());
    assert_eq!(captured.attempt, 0);
    assert!(to_wait(&fresh, &next).is_err());
    assert_eq!(count(b), (3, 1, 2, 1));
}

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
