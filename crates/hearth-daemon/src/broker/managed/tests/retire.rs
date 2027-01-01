mod history;
mod restart;
mod terminal;

use super::*;
use super::{
    dispatch::{pool, request},
    receipt::valid,
};
use hearth_client::{
    document::Signed,
    managed::{Disposition, Ending, Handback, Outcome, Surrender},
};

pub(super) fn interrupted(
    d: &Disposition,
    n: u8,
    kind: Ending,
) -> (Signed<Handback>, Signed<Surrender>) {
    let g = &d.award.as_ref().unwrap().grant.body;
    let h = Handback {
        grant: g.reference(),
        reservation: g.reservation.clone(),
        unit: if kind == Ending::NoStart {
            String::new()
        } else {
            hash(81)
        },
        ending: kind,
        result: String::new(),
        exit: hash(82),
        confirmation: hash(83),
        observed: g.issued + 25,
    }
    .sign(&key(n + 50))
    .unwrap();
    let s = Surrender {
        grant: g.reference(),
        handback: h.body.reference(),
        issued: g.issued + 26,
    }
    .sign(&key(n + 3))
    .unwrap();
    (h, s)
}

#[tokio::test]
async fn an_interrupted_attempt_reopens_only_after_both_signed_decisions() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 2, 4);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let first = request(&p[0], 1, 1);
    let d = b.poll_at(&first, || BASE + 200).unwrap();
    let (proof, out) = valid(&plan, &p[0], &first, &d);
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    let wrong = h.body.clone().sign(&key(4)).unwrap();
    assert!(b.reconcile_at(&wrong, Some(&s), || BASE + 230).is_err());
    let fake = s.body.clone().sign(&key(51)).unwrap();
    assert!(b.reconcile_at(&h, Some(&fake), || BASE + 230).is_err());
    assert!(b.reconcile_at(&h, None, || BASE + 230).is_err());
    assert_eq!(
        b.poll_at(&request(&p[1], 2, 1), || BASE + 235)
            .unwrap()
            .answer
            .body
            .outcome,
        Outcome::Waiting
    );
    let cfg = b.config.clone();
    drop(lab.broker);
    let b = Broker::open(cfg).unwrap().with_device_control().unwrap();
    assert!(b.reconcile_at(&h, Some(&s), || BASE + 245).unwrap());
    assert!(!b.reconcile_at(&h, Some(&s), || BASE + 246).unwrap());
    let next = request(&p[1], 2, 2);
    let second = b.poll_at(&next, || BASE + 250).unwrap();
    let old = d.award.as_ref().unwrap();
    let new = second.award.as_ref().unwrap();
    assert_eq!(old.task.slot, new.task.slot);
    assert_eq!(new.grant.body.attempt, 2);
    assert_ne!(old.grant.body.lease, new.grant.body.lease);
    assert!(!b.reconcile_at(&h, Some(&s), || BASE + 270).unwrap());
    assert!(
        b.current_at(&plan, &p[0], &first, &d, || BASE + 300)
            .is_err()
    );
    assert!(b.accept_at(&proof, &out, || BASE + 300).await.is_err());
    let (proof, out) = valid(&plan, &p[1], &next, &second);
    let ack = b.accept_at(&proof, &out, || BASE + 330).await.unwrap();
    let (late, wrong) = interrupted(&second, 2, Ending::Interrupted);
    assert!(b.reconcile_at(&late, Some(&wrong), || BASE + 340).is_err());
    assert_eq!(
        b.accept_at(&proof, &out, || BASE + 900_000).await.unwrap(),
        ack
    );
}

#[test]
fn time_does_not_free_a_pool_and_a_finished_result_requires_explicit_surrender() {
    for finished in [false, true] {
        let lab = Lab::new();
        let b = &lab.broker;
        let (plan, p) = pool(&lab, 1, 4);
        b.enqueue_at(&plan, || BASE + 160).unwrap();
        let r = request(&p[0], 1, 1);
        let d = b.poll_at(&r, || BASE + 200).unwrap();
        let mut h = interrupted(&d, 1, Ending::NoStart).0;
        if finished {
            h = valid(&plan, &p[0], &r, &d).0.handback;
        }
        b.transact(|db| {
            assert_eq!(store::active_leases_of(db, &lab.owner.member)?, 1);
            Ok(())
        })
        .unwrap();
        assert!(b.reconcile_at(&h, None, || BASE + 60_199).is_err());
        if finished {
            assert!(b.reconcile_at(&h, None, || BASE + 60_200).is_err());
            let s = Surrender {
                grant: h.body.grant.clone(),
                handback: h.body.reference(),
                issued: BASE + 60_210,
            }
            .sign(&key(4))
            .unwrap();
            assert!(b.reconcile_at(&h, Some(&s), || BASE + 60_220).unwrap());
        } else {
            assert!(b.reconcile_at(&h, None, || BASE + 60_200).unwrap());
        }
        b.transact(|db| {
            assert_eq!(store::active_leases_of(db, &lab.owner.member)?, 0);
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn changing_devices_does_not_reset_a_members_failure_limit() {
    let mut lab = Lab::new();
    lab.broker.config.policy.max_failed_attempts = 4;
    let (plan, p) = pool(&lab, 2, 4);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 165).unwrap();
    for (i, device) in p.iter().enumerate() {
        let n = i as u8 + 1;
        let now = BASE + 200 * i64::from(n);
        let r = request(device, n, 1);
        let d = b.poll_at(&r, || now).unwrap();
        let (h, s) = interrupted(&d, n, Ending::Interrupted);
        assert!(b.reconcile_at(&h, Some(&s), || now + 50).unwrap());
    }
    let d = b.poll_at(&request(&p[0], 1, 2), || BASE + 500).unwrap();
    assert_eq!(d.answer.body.outcome, Outcome::Waiting);
    b.transact(|db| {
        let n: u32 = db.query_row(
            "SELECT COUNT(*) FROM managed_slots WHERE state='closed'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(n, 1);
        Ok(())
    })
    .unwrap();
}
