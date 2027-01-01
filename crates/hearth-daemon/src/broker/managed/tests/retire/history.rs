use super::*;
use hearth_client::managed::view::{Inspect, Phase, Readout};
use hearth_client::managed::{OwnerPlan, Policy, Request};

fn start(lab: &Lab) -> (OwnerPlan, Vec<Policy>, Disposition) {
    let (plan, p) = pool(lab, 2, 4);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, _) = valid(&plan, &p[0], &r, &d);
    assert!(b.start_at(&proof.start(), || BASE + 220).unwrap());
    (plan, p, d)
}

fn phase(b: &Broker, plan: &OwnerPlan, now: i64) -> Result<Phase> {
    let owner = &plan.order.body.provider;
    let q = Inspect::Status {
        job: plan.order.body.job.clone(),
        from: 0,
    };
    let snapshot = b.transact(|db| b.observe_managed(db, owner, &q, now))?;
    let Readout::Status { page } = snapshot.data else {
        panic!()
    };
    Ok(page.rows[0].phase)
}

fn blocked(b: &Broker, plan: &OwnerPlan, poll: &Request, at: i64, expected: u32) {
    let read = phase(b, plan, at);
    let granted = b.poll_at(poll, || at);
    assert!(
        matches!(&granted, Err(BrokerError::Storage(_))),
        "grant on uncertain return: {:?}",
        granted.ok().map(|d| d.answer.body.outcome)
    );
    assert!(read.is_err());
    assert_eq!(counts(b), (expected, expected, expected));
}

fn counts(b: &Broker) -> (u32, u32, u32) {
    b.transact(|db| {
        Ok(db.query_row(
            "SELECT (SELECT count(*) FROM managed_polls),
                (SELECT count(*) FROM managed_fences),
                (SELECT count(*) FROM managed_attempts)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?)
    })
    .unwrap()
}

#[test]
fn a_new_grant_cannot_predate_the_committed_return_after_a_restart() {
    let lab = Lab::new();
    let (plan, p, d) = start(&lab);
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    let at = BASE + 300;
    assert!(lab.broker.reconcile_at(&h, Some(&s), || at).unwrap());
    let cfg = lab.broker.config.clone();
    drop(lab.broker);
    let b = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let next = request(&p[1], 2, 1);
    assert_eq!(b.poll_at(&request(&p[0], 1, 1), || at - 1).unwrap(), d);
    blocked(&b, &plan, &next, at - 1, 1);
    assert_eq!(phase(&b, &plan, at).unwrap(), Phase::Retry);
    let answer = b.poll_at(&next, || at).unwrap();
    let grant = &answer.award.as_ref().unwrap().grant.body;
    assert_eq!((grant.shard, grant.attempt, grant.issued), (0, 2, at));
    assert_eq!(b.poll_at(&next, || at + 1).unwrap(), answer);
    assert_eq!(counts(&b), (2, 2, 2));
}

#[test]
fn a_bad_surrender_cannot_make_a_retry_visible_or_consume_a_fresh_poll() {
    let lab = Lab::new();
    let (plan, p, d) = start(&lab);
    let b = &lab.broker;
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    let at = BASE + 300;
    assert!(b.reconcile_at(&h, Some(&s), || at).unwrap());
    let next = request(&p[1], 2, 1);
    let replace = |release: Vec<u8>| {
        b.transact(|db| {
            stored_one(db.execute("UPDATE managed_attempts SET release=?1", [release])?)
        })
        .unwrap()
    };
    let no_start = interrupted(&d, 1, Ending::NoStart);
    for bad in [
        serde_json::to_vec(&no_start).unwrap(),
        serde_json::to_vec(&(&h, s.body.clone().sign(&key(5)).unwrap())).unwrap(),
        serde_json::to_vec(&(&h, None::<Signed<Surrender>>)).unwrap(),
        serde_json::to_vec(&(&h, &s))
            .unwrap()
            .into_iter()
            .chain([b' '])
            .collect(),
    ] {
        replace(bad);
        blocked(b, &plan, &next, at, 1);
    }
    replace(serde_json::to_vec(&(&h, &s)).unwrap());
    assert_eq!(phase(b, &plan, at).unwrap(), Phase::Retry);
    assert!(b.poll_at(&next, || at).unwrap().award.is_some());
}

#[test]
fn an_earlier_return_must_not_overlap_a_later_grant() {
    let lab = Lab::new();
    let (plan, p, d) = start(&lab);
    let b = &lab.broker;
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    assert!(b.reconcile_at(&h, Some(&s), || BASE + 250).unwrap());
    let at = BASE + 300;
    let next = b.poll_at(&request(&p[1], 2, 1), || at).unwrap();
    let (h, s) = interrupted(&next, 2, Ending::NoStart);
    assert!(b.reconcile_at(&h, Some(&s), || at + 40).unwrap());
    let change = |time| {
        b.transact(|db| {
            stored_one(db.execute(
                "UPDATE managed_attempts SET returned_ms=?1 WHERE attempt=1",
                [time],
            )?)
        })
        .unwrap()
    };
    let third = request(&p[0], 1, 2);
    for bad in [at + 1, at + 50] {
        change(bad);
        blocked(b, &plan, &third, at + 45, 2);
    }
    change(at);
    assert_eq!(phase(b, &plan, at + 45).unwrap(), Phase::Retry);
    let grant = b
        .poll_at(&third, || at + 45)
        .unwrap()
        .award
        .unwrap()
        .grant
        .body;
    assert_eq!((grant.shard, grant.attempt), (0, 3));
}

#[test]
fn the_recorded_reconciliation_time_controls_expiry_even_after_clock_recovery() {
    for finished in [false, true] {
        let lab = Lab::new();
        let (plan, p, d) = start(&lab);
        let b = &lab.broker;
        let expires = d.award.as_ref().unwrap().permit.body.expires;
        let handback = if finished {
            valid(&plan, &p[0], &request(&p[0], 1, 1), &d).0.handback
        } else {
            interrupted(&d, 1, Ending::Interrupted).0
        };
        let surrender = finished.then(|| {
            Surrender {
                grant: handback.body.grant.clone(),
                handback: handback.body.reference(),
                issued: expires,
            }
            .sign(&key(4))
            .unwrap()
        });
        assert!(
            b.reconcile_at(&handback, surrender.as_ref(), || expires)
                .unwrap()
        );
        let mut next = request(&p[1], 2, 1);
        next.poll.body.issued = expires;
        next.poll = next.poll.body.sign(&key(5)).unwrap();
        b.transact(|db| {
            db.execute("UPDATE owner_devices SET last_seen_s=?1", [expires / 1000])?;
            Ok(())
        })
        .unwrap();
        let set = |state: &str, time: i64, s: Option<&Signed<Surrender>>| {
            b.transact(|db| {
                stored_one(db.execute(
                    "UPDATE managed_attempts SET state=?1,returned_ms=?2,release=?3",
                    params![state, time, serde_json::to_vec(&(&handback, s)).unwrap()],
                )?)
            })
            .unwrap()
        };
        let too_early = if finished { expires } else { expires - 1 };
        set("expired", too_early, None);
        blocked(b, &plan, &next, expires + 1, 1);
        set(
            if finished { "surrendered" } else { "expired" },
            expires,
            surrender.as_ref(),
        );
        assert_eq!(phase(b, &plan, expires + 1).unwrap(), Phase::Retry);
        assert!(b.poll_at(&next, || expires + 1).unwrap().award.is_some());
    }
}

#[tokio::test]
async fn opening_an_accepted_slot_by_mistake_cannot_repeat_the_work() {
    let lab = Lab::new();
    let (plan, p, d) = start(&lab);
    let b = &lab.broker;
    let (proof, output) = valid(&plan, &p[0], &request(&p[0], 1, 1), &d);
    let at = BASE + 300;
    let ack = b.accept_at(&proof, &output, || at).await.unwrap();
    let next = request(&p[1], 2, 1);
    let state = |name: &str| {
        b.transact(|db| stored_one(db.execute("UPDATE managed_slots SET state=?1", [name])?))
            .unwrap()
    };
    state("open");
    blocked(b, &plan, &next, at, 1);
    state("accepted");
    assert_eq!(phase(b, &plan, at).unwrap(), Phase::PendingAudit);
    assert_eq!(b.accept_at(&proof, &output, || at).await.unwrap(), ack);
    assert_eq!(
        b.poll_at(&next, || at).unwrap().answer.body.outcome,
        Outcome::Waiting
    );
    assert_eq!(counts(b), (2, 2, 1));
}
