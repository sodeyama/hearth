use super::*;
use hearth_client::managed::{Outcome, OwnerPlan, Policy, Poll, PoolHold, Request};

pub(super) fn pool(lab: &Lab, count: u8, items: u32) -> (OwnerPlan, Vec<Policy>) {
    let (plan, p) = queue::prepare(lab, count, items);
    lab.broker
        .transact(|db| {
            db.execute("UPDATE owner_devices SET last_seen_s=?1", [BASE / 1000])?;
            Ok(())
        })
        .unwrap();
    (plan, p)
}

pub(super) fn request(p: &Policy, n: u8, seq: u8) -> Request {
    let host = &p.host;
    let mut offer = consent::permission(host, n, p.revision).1.body;
    offer.policy = p.digest().unwrap();
    let hold = PoolHold {
        host: host.clone(),
        offer: offer.reference(),
        reservation: format!("{n:02x}{seq:02x}").repeat(16),
        epoch: i64::from(seq),
        memory_gib: 4,
        issued: BASE + 180,
        expires: BASE + 800_000,
    }
    .sign(&key(n + 50))
    .unwrap();
    let poll = Poll {
        home: host.owner.guild.clone(),
        target: host.device.target.clone(),
        offer: offer.reference(),
        hold: hold.body.reference(),
        id: id(seq),
        issued: BASE + 190,
    }
    .sign(&key(n + 3))
    .unwrap();
    Request { poll, hold }
}

#[test]
fn a_fresh_device_report_only_unblocks_a_new_poll() {
    let cutoff = BASE + hearth_client::device::FRESH * 1000;
    for now in [cutoff - 1, cutoff, cutoff + 1] {
        let lab = Lab::new();
        let (plan, policies) = pool(&lab, 1, 16);
        let p = &policies[0];
        let b = &lab.broker;
        b.enqueue_at(&plan, || BASE + 170).unwrap();
        let first = request(p, 1, 1);
        assert!(first.current(&p.host, now));
        let reply = b.poll_at(&first, || now).unwrap();
        if now < cutoff {
            assert!(reply.verify_own(&plan, p, &first).is_some());
            continue;
        }
        assert_eq!(reply.answer.body.outcome, Outcome::Waiting);
        assert!(reply.authentic(&p.host, &first) && reply.award.is_none());
        b.transact(|db| {
            let target = &p.host.device.target;
            let seen = now / 1000;
            assert!(store::reports::update(db, target, 1, 0, seen, &hash(1))?);
            Ok(())
        })
        .unwrap();
        assert_eq!(b.poll_at(&first, || now).unwrap(), reply);
        let next = request(p, 1, 2);
        let granted = b.poll_at(&next, || now).unwrap();
        assert!(granted.verify_own(&plan, p, &next).is_some());
        assert_eq!(b.poll_at(&first, || now).unwrap(), reply);
    }
}

#[test]
fn a_persisted_trial_pool_stays_unavailable_without_a_valid_return() {
    let l = Lab::new();
    let (plan, p) = pool(&l, 1, 16);
    let b = &l.broker;
    b.enqueue_at(&plan, || BASE + 170).unwrap();
    let pin = &p[0].host;
    let first = request(&p[0], 1, 1);
    let h = &first.hold.body;
    b.transact(|db|{
        db.execute("INSERT INTO managed_fences(pool,epoch,reservation) VALUES(?1,?2,?3)",
            params![pin.pool,h.epoch,h.reservation])?;
        db.execute("INSERT INTO scoped_bids(reference,writer,route,execution,pool,offer,reservation,poll,binding,provision,bid,issued_ms)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,x'01',x'01',x'01',?9)",
            params![hash(9),pin.owner.member,hash(8),pin.device.execution,pin.pool,hash(7),h.reservation,first.poll.body.id,BASE+200])?;
        assert_eq!(store::active_leases_of(db,&l.owner.member)?,1);
        Ok(())
    }).unwrap();
    assert!(b.poll_at(&first, || BASE + 201).is_err());
    let next = request(&p[0], 1, 2);
    let waiting = b.poll_at(&next, || BASE + 202).unwrap();
    assert!(waiting.award.is_none());
    assert!(matches!(
        waiting.answer.body.outcome,
        Outcome::Waiting | Outcome::Refused
    ));
    b.transact(|db| {
        assert_eq!(store::active_leases_of(db, &l.owner.member)?, 1);
        Ok(())
    })
    .unwrap();
}
#[test]
fn old_answers_are_immutable_even_across_a_restart_or_withdrawal() {
    let lab = Lab::new();
    let (plan, p) = pool(&lab, 1, 16);
    let b = &lab.broker;
    let first = request(&p[0], 1, 1);
    let wait = b.poll_at(&first, || BASE + 200).unwrap();
    assert_eq!(wait.answer.body.outcome, Outcome::Waiting);
    b.enqueue_at(&plan, || BASE + 210).unwrap();
    assert_eq!(b.poll_at(&first, || BASE + 215).unwrap(), wait);
    let mut same = first.clone();
    same.poll.body.id = id(71);
    same.poll = same.poll.body.sign(&key(4)).unwrap();
    let no = b.poll_at(&same, || BASE + 220).unwrap();
    assert_eq!(no.answer.body.outcome, Outcome::Refused);
    let next = request(&p[0], 1, 2);
    let a = b.poll_at(&next, || BASE + 230).unwrap();
    assert!(a.verify_own(&plan, &p[0], &next).is_some());
    let award = a.award.as_ref().unwrap();
    assert_eq!(award.task.shard, 0);
    assert_eq!(award.permit.body.expires, BASE + 60_230);
    assert_eq!(award.grant.body.expires, BASE + 300_230);
    b.withdraw_permission_at(&p[0].host, &next.poll.body.offer, || BASE + 240)
        .unwrap();
    let cfg = b.config.clone();
    drop(lab.broker);
    let b = Broker::open(cfg).unwrap().with_device_control().unwrap();
    for (r, answer) in [(&first, wait), (&same, no), (&next, a)] {
        assert_eq!(b.poll_at(r, || BASE + 910_000).unwrap(), answer);
    }
    let mut other = request(&p[0], 1, 3);
    assert_eq!(
        b.poll_at(&other, || BASE + 250)
            .unwrap()
            .answer
            .body
            .outcome,
        Outcome::Refused
    );
    other.poll.body.id = next.poll.body.id;
    other.poll = other.poll.body.sign(&key(4)).unwrap();
    assert!(b.poll_at(&other, || BASE + 260).is_err());
}

#[test]
fn an_expired_decision_rolls_back_the_grant_and_keeps_the_rejection() {
    let lab = Lab::new();
    let (plan, p) = pool(&lab, 1, 16);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 170).unwrap();
    let r = request(&p[0], 1, 1);
    let mut at = [BASE + 200, BASE + 60_200].into_iter();
    let expired = b.poll_at(&r, || at.next().unwrap()).unwrap();
    assert_eq!(expired.answer.body.outcome, Outcome::Refused);
    assert_eq!(b.poll_at(&r, || BASE + 200).unwrap(), expired);
    let mut forged = r.clone();
    forged.poll = forged.poll.body.sign(&key(2)).unwrap();
    assert!(b.poll_at(&forged, || BASE + 201).is_err());
    let ok = b.poll_at(&request(&p[0], 1, 2), || BASE + 202).unwrap();
    assert_eq!(ok.award.unwrap().grant.body.attempt, 1);
    b.transact(|db| {
        assert_eq!(store::active_leases_of(db, &lab.owner.member)?, 1);
        let n: u32 = db.query_row("SELECT COUNT(*) FROM managed_polls", [], |r| r.get(0))?;
        assert_eq!(n, 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_authenticated_time_rejection_remains_final_after_clock_correction() {
    let lab = Lab::new();
    let (plan, p) = pool(&lab, 1, 16);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 170).unwrap();
    for (seq, when) in [(1, BASE + 189), (2, BASE + 60_191)] {
        let r = request(&p[0], 1, seq);
        let rejected = b.poll_at(&r, || when).unwrap();
        assert!(rejected.authentic(&p[0].host, &r));
        assert_eq!(rejected.answer.body.outcome, Outcome::Refused);
        assert_eq!(b.poll_at(&r, || BASE + 190).unwrap(), rejected);
        let mut retry = r.clone();
        retry.poll.body.id = id(seq + 10);
        retry.poll = retry.poll.body.sign(&key(4)).unwrap();
        let repeated = b.poll_at(&retry, || BASE + 191).unwrap();
        assert_eq!(repeated.answer.body.outcome, Outcome::Refused);
    }
    assert!(
        b.poll_at(&request(&p[0], 1, 3), || BASE + 192)
            .unwrap()
            .award
            .is_some()
    );
}
