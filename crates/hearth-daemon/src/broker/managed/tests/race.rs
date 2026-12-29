use super::dispatch::{pool, request};
use super::*;
use hearth_client::managed::{Outcome, Request};

fn change(
    mut r: Request,
    n: u8,
    alter: impl FnOnce(&mut hearth_client::managed::PoolHold),
) -> Request {
    alter(&mut r.hold.body);
    r.hold = r.hold.body.sign(&key(n + 50)).unwrap();
    r.poll.body.hold = r.hold.body.reference();
    r.poll = r.poll.body.sign(&key(n + 3)).unwrap();
    r
}

#[test]
fn two_independent_controllers_cannot_hold_the_same_slot() {
    for items in [4, 16] {
        let lab = Lab::new();
        let (plan, p) = pool(&lab, 2, items);
        let b = &lab.broker;
        b.enqueue_at(&plan, || BASE + 160).unwrap();
        let other = Broker::open(b.config.clone())
            .unwrap()
            .with_device_control()
            .unwrap();
        let first = request(&p[0], 1, 1);
        let second = request(&p[1], 2, 1);
        let gate = std::sync::Barrier::new(2);
        let poll = |controller: &Broker, r: &Request| {
            gate.wait();
            controller.poll_at(r, || BASE + 200).unwrap()
        };
        let (left, right) = std::thread::scope(|s| {
            let a = s.spawn(|| poll(b, &first));
            let d = s.spawn(|| poll(&other, &second));
            (a.join().unwrap(), d.join().unwrap())
        });
        let mut assigned = vec![];
        for (i, (val, r)) in [(left, first), (right, second)].into_iter().enumerate() {
            assert!(val.authentic(&p[i].host, &r));
            if let Some(a) = &val.award {
                assert!(val.verify_own(&plan, &p[i], &r).is_some());
                assigned.push(a.task.shard);
            } else {
                assert_eq!(val.answer.body.outcome, Outcome::Waiting);
            }
        }
        assigned.sort();
        assert_eq!(assigned, if items == 4 { vec![0] } else { vec![0, 1] });
    }
}

#[test]
fn skip_unavailable_devices_and_keep_order_and_member_limits() {
    for (limit, member) in [(1, 3), (2, 1), (2, 2)] {
        let mut lab = Lab::new();
        lab.broker.config.policy.max_leases_per_worker = member;
        let (mut plan, p) = pool(&lab, 2, 16);
        let b = &lab.broker;
        plan.order.body.limit = limit;
        plan.order = plan.order.body.sign(&key(2)).unwrap();
        b.enqueue_at(&plan, || BASE + 160).unwrap();
        let small = change(request(&p[0], 1, 1), 1, |h| h.memory_gib = 1);
        let poll = |r: Request| b.poll_at(&r, || BASE + 200).unwrap().answer.body.outcome;
        assert_eq!(poll(small), Outcome::Waiting);
        assert_eq!(poll(request(&p[1], 2, 1)), Outcome::Granted);
        assert_eq!(poll(request(&p[1], 2, 2)), Outcome::Waiting);
        let last = if member.min(limit) == 1 {
            Outcome::Waiting
        } else {
            Outcome::Granted
        };
        assert_eq!(poll(request(&p[0], 1, 2)), last);
        b.transact(|db| {
            assert_eq!(
                store::active_leases_of(db, &lab.owner.member)?,
                limit.min(member)
            );
            Ok(())
        })
        .unwrap();
        let mut replacement = plan.clone();
        replacement.order.body.generation = 2;
        replacement.order.body.id = id(88);
        replacement.order.body.issued = BASE + 300;
        replacement.order = replacement.order.body.sign(&key(2)).unwrap();
        assert!(b.enqueue_at(&replacement, || BASE + 300).is_err());
    }
}

#[test]
fn named_work_never_moves_to_an_unlisted_device() {
    let lab = Lab::new();
    let (plan, p) = pool(&lab, 1, 16);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let (host, registration) = lab.install(3);
    b.enroll_execution_at(&host, &registration, || BASE + 2)
        .unwrap();
    let mut third = p[0].clone();
    third.host = host;
    let mut o = consent::permission(&third.host, 3, 1).1.body;
    o.policy = third.digest().unwrap();
    b.record_permission_at(&third, &o.sign(&key(6)).unwrap(), || BASE + 100)
        .unwrap();
    b.transact(|db| {
        db.execute(
            "UPDATE owner_devices SET last_seen_s=?1 WHERE id=?2",
            params![BASE / 1000, id(3)],
        )?;
        db.execute(
            "UPDATE owner_devices SET last_seen_s=NULL WHERE id=?1",
            [id(1)],
        )?;
        Ok(())
    })
    .unwrap();
    for (device, n) in [(&third, 3), (&p[0], 1)] {
        let val = b.poll_at(&request(device, n, 1), || BASE + 200).unwrap();
        assert_eq!(val.answer.body.outcome, Outcome::Waiting);
    }
    b.transact(|db| {
        assert_eq!(store::active_leases_of(db, &lab.owner.member)?, 0);
        Ok(())
    })
    .unwrap();
}

#[test]
#[ignore = "manual owner queue timing"]
fn measure_owner_queue_with_ten_thousand_shards() {
    let lab = Lab::new();
    let (plan, p) = pool(&lab, 2, 40_000);
    let b = &lab.broker;
    let start = std::time::Instant::now();
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let enqueue = start.elapsed();
    let first = request(&p[0], 1, 1);
    let second = request(&p[1], 2, 1);
    let start = std::time::Instant::now();
    let a = b.poll_at(&first, || BASE + 200).unwrap();
    let c = b.poll_at(&second, || BASE + 210).unwrap();
    let allocate = start.elapsed();
    assert_ne!(
        a.award.as_ref().unwrap().task.shard,
        c.award.unwrap().task.shard
    );
    let start = std::time::Instant::now();
    for _ in 0..100 {
        assert_eq!(b.poll_at(&first, || BASE + 900_000).unwrap(), a);
    }
    let replays = start.elapsed();
    b.transact(|db| {
        let open: u32 = db.query_row(
            "SELECT COUNT(*) FROM managed_slots WHERE state='open'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(open, 9998);
        assert_eq!(store::active_leases_of(db, &lab.owner.member)?, 2);
        Ok(())
    })
    .unwrap();
    eprintln!("10000 slots {enqueue:?}, 2 allocations {allocate:?}, 100 retries {replays:?}");
}
