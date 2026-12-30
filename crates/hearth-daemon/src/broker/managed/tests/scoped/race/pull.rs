use super::super::{assess::for_route, witness::reopen};
mod wait;
use super::*;
use crate::ScopedPull;
use hearth_client::scoped::Limits;

fn pull(db: &Broker, r: &Rig, c: &Limits) -> Result<ScopedPull> {
    db.pull_scoped_trial(db, &r.offer(&|| r.local()), c)
}

#[test]
fn a_single_remaining_shard_can_move_only_after_the_first_writer_checks_in() {
    let l = Lab::new();
    let b = &l.broker;
    let writers = [participant(&l, 41), participant(&l, 42)];
    let file = one(&l, &writers, 10);
    let rig = |i: usize| {
        let m = 41 + i as u8;
        let n = i as u8 + 1;
        let pin = install(&l, &writers[i], m, n);
        let r = Rig::new(&l, &l, None, &file, &pin, m, n);
        let caps = for_route(&l, &l, &r.route, 6, 20.0);
        (r, caps, n)
    };
    let stations = [rig(0), rig(1)];
    let gate = Barrier::new(2);
    let poll = |n: usize| {
        let (r, c, _) = &stations[n];
        gate.wait();
        pull(b, r, c).unwrap()
    };
    let decisions = thread::scope(|t| {
        let first = t.spawn(|| poll(0));
        let other = poll(1);
        [first.join().unwrap(), other]
    });
    let winner = decisions
        .iter()
        .position(|s| matches!(s, ScopedPull::Committed { .. }))
        .unwrap();
    let other = 1 - winner;
    let (a, left, n) = &stations[winner];
    let (c, right, m) = &stations[other];
    let ScopedPull::Committed { choice, .. } = &decisions[winner] else {
        unreachable!()
    };
    assert!(matches!(
        decisions[other],
        ScopedPull::Waiting | ScopedPull::Reserved { .. }
    ));
    let fresh = reopen(b);
    assert_eq!(pull(&fresh, a, left).unwrap(), decisions[winner]);
    assert_eq!(pull(&fresh, c, right).unwrap(), decisions[other]);
    assert_eq!(
        (choice.choice.body.shard, choice.choice.body.attempt),
        (0, 1)
    );
    let bid = &choice.bid;
    let end = b
        .release_scoped(b, &a.job, &a.route, bid, &proof(a, bid, *n))
        .unwrap();
    assert!(pull(b, a, left).is_err());
    assert_eq!(pull(&fresh, c, right).unwrap(), decisions[other]);
    assert!(b.acknowledge_scoped_return(&a.job, &end).unwrap());
    let next_rig = match decisions[other] {
        ScopedPull::Waiting => {
            assert_eq!(pull(&fresh, c, right).unwrap(), ScopedPull::Waiting);
            Some(renew(c, 41 + other as u8, *m))
        }
        ScopedPull::Reserved { .. } => None,
        _ => unreachable!(),
    };
    let c = next_rig.as_ref().unwrap_or(c);
    let next = pull(&fresh, c, right).unwrap();
    assert_eq!(pull(b, c, right).unwrap(), next);
    let ScopedPull::Committed {
        choice: replacement,
        ..
    } = next
    else {
        panic!()
    };
    assert_ne!(
        choice.route.willing.body.writer,
        replacement.route.willing.body.writer
    );
    assert_eq!(
        (
            replacement.choice.body.shard,
            replacement.choice.body.attempt
        ),
        (0, 2)
    );
    assert!(!fresh.acknowledge_scoped_return(&a.job, &end).unwrap());
    assert!(b.jobs().unwrap().is_empty());
}

#[test]
fn a_named_approval_rejects_the_first_outsider_and_resumes_each_durable_step() {
    let l = Lab::new();
    let b = &l.broker;
    let writer = participant(&l, 41);
    let outsider = participant(&l, 42);
    let file = one(&l, std::slice::from_ref(&writer), 7);
    let outside = install(&l, &outsider, 42, 2);
    let extra = Rig::new(&l, &l, None, &file, &outside, 42, 2);
    let wrong = for_route(&l, &l, &extra.route, 4, 25.0);
    assert!(pull(b, &extra, &wrong).is_err());
    assert!(b.recover_scoped_bid(&outside, &extra.p).is_err());
    let pin = install(&l, &writer, 41, 1);
    let r = Rig::new(&l, &l, None, &file, &pin, 41, 1);
    let terms = for_route(&l, &l, &r.route, 4, 25.0);
    let local = || r.local();
    let x = r.offer(&local);
    let issued = b.offer_for_shard(b, &x, &terms).unwrap().unwrap();
    let a = reopen(b);
    assert_eq!(issued, a.recover_scoped_bid(&pin, &r.p).unwrap());
    let changed = for_route(&l, &l, &r.route, 6, 35.0);
    assert!(pull(&a, &r, &changed).is_err());
    assert!(a.choose_scoped(&a, &x, &issued).is_err());
    let chosen = a
        .choose_under(&a, &x, &issued, Some(&terms))
        .unwrap()
        .unwrap();
    assert!(pull(&a, &r, &changed).is_err());
    let p = reopen(b);
    let hold = p
        .prepare_scoped_budget(&p, &x, &chosen, &terms)
        .unwrap()
        .unwrap();
    let fresh = reopen(b);
    let ready = pull(&fresh, &r, &terms).unwrap();
    assert_eq!(ready, pull(b, &r, &terms).unwrap());
    let ScopedPull::Committed { choice, budget } = ready else {
        panic!()
    };
    assert_eq!(*choice, chosen);
    assert_eq!(budget.preparation, hold);
    assert_eq!(choice.bid, issued);
    assert!(pull(b, &extra, &wrong).is_err());
}
