use super::*;
mod retry;
use hearth_client::document::Signed;
use hearth_client::managed::{
    Outcome, Policy,
    trial::{Admission, Endorsement, Receipt, Requirement, TrialPoll, TrialReply},
};

fn lookup(
    b: &Broker,
    p: &TrialPoll,
    doc: &Admission,
    receipt: &Signed<Receipt>,
    policy: &Policy,
) -> Result<Option<TrialReply>> {
    let k = if p.request.hold.body.host.device.execution == key(4).public_key() {
        key(4)
    } else {
        key(5)
    };
    let q = p
        .inquire(
            crate::random_id().unwrap(),
            Utc::now().timestamp_millis(),
            &k,
        )
        .unwrap();
    let answer = b.lookup_dispatch(p, &q)?;
    assert!(answer.answers(p, &q, Utc::now().timestamp_millis(), doc, receipt, policy));
    Ok(answer.body.decision)
}

fn prepared(l: &Lab) -> (Admission, Signed<Receipt>, Vec<Policy>) {
    let (plan, p) = dispatch::pool(l, 2, 16);
    let doc = trial::intent(l, &plan, 71);
    let receipt = l.broker.admit_trial_at(&doc, || BASE + 180).unwrap();
    assert!(receipt.body.admitted);
    (doc, receipt, p)
}

fn call(doc: &Admission, r: &Signed<Receipt>, p: &Policy, n: u8, seq: u8) -> TrialPoll {
    TrialPoll::sign(
        doc,
        r,
        p,
        dispatch::request(p, n, seq),
        Requirement {
            intent: id(seq + 80),
            minimum_ms: 5_000,
        },
        &key(n + 3),
        |claim, request| Endorsement::attest(claim, request, &key(n + 50)),
    )
    .unwrap()
}

#[test]
fn a_trial_dispatch_is_resolved_once_and_cannot_change_routes_or_slots() {
    let lab = Lab::new();
    let (doc, r, p) = prepared(&lab);
    let b = &lab.broker;
    let a = call(&doc, &r, &p[0], 1, 1);
    assert!(lookup(b, &a, &doc, &r, &p[0]).unwrap().is_none());
    let stale = a.inquire(id(220), BASE + 1500, &key(4)).unwrap();
    assert!(b.lookup_dispatch(&a, &stale).is_err());
    let mut wrong = a
        .inquire(id(221), Utc::now().timestamp_millis(), &key(4))
        .unwrap();
    wrong = wrong.body.sign(&key(5)).unwrap();
    assert!(b.lookup_dispatch(&a, &wrong).is_err());
    assert!(b.poll_at(&a.request, || BASE + 210).is_err());
    let other = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let fence = std::sync::Barrier::new(2);
    let send = |b: &Broker| {
        fence.wait();
        b.dispatch_trial_at(&a, || BASE + 220).unwrap()
    };
    let (first, retry) = std::thread::scope(|s| {
        let one = s.spawn(|| send(b));
        let two = s.spawn(|| send(&other));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_eq!(first, retry);
    assert!(first.matches(&a, &doc, &r, &p[0]));
    assert_eq!(first.decision.award.as_ref().unwrap().task.shard, 0);
    assert!(b.poll_at(&a.request, || BASE + 222).is_err());
    let mut changed = a.clone();
    changed.claim.body.minimum_ms += 1;
    changed.claim = changed.claim.body.sign(&key(4)).unwrap();
    assert!(!changed.authentic());
    assert!(b.dispatch_trial_at(&changed, || BASE + 230).is_err());
    changed.endorsement = Endorsement::attest(&changed.claim, &changed.request, &key(51)).unwrap();
    assert!(changed.authentic());
    assert!(b.dispatch_trial_at(&changed, || BASE + 230).is_err());
    assert!(lookup(b, &changed, &doc, &r, &p[0]).is_err());
    let busy = call(&doc, &r, &p[0], 1, 2);
    let mut reuse = busy.clone();
    reuse.claim.body.intent = a.claim.body.intent.clone();
    reuse.claim = reuse.claim.body.sign(&key(4)).unwrap();
    reuse.endorsement = Endorsement::attest(&reuse.claim, &reuse.request, &key(51)).unwrap();
    assert!(reuse.authentic());
    assert!(b.dispatch_trial_at(&reuse, || BASE + 231).is_err());
    let waiting = b.dispatch_trial_at(&busy, || BASE + 232).unwrap();
    assert_eq!(waiting.decision.answer.body.outcome, Outcome::Waiting);
    assert!(waiting.decision.award.is_none());
    let second = call(&doc, &r, &p[1], 2, 1);
    let next = b.dispatch_trial_at(&second, || BASE + 238).unwrap();
    assert_eq!(next.decision.award.as_ref().unwrap().task.shard, 1);
    let cfg = b.config.clone();
    drop(other);
    drop(lab.broker);
    let opened = Broker::open(cfg).unwrap().with_device_control().unwrap();
    assert_eq!(
        lookup(&opened, &a, &doc, &r, &p[0]).unwrap().unwrap(),
        first
    );
    assert_eq!(
        lookup(&opened, &busy, &doc, &r, &p[0]).unwrap().unwrap(),
        waiting
    );
    assert_eq!(
        opened
            .dispatch_trial_at(&busy, || panic!("no new decision"))
            .unwrap(),
        waiting
    );
    assert_eq!(
        lookup(&opened, &second, &doc, &r, &p[1]).unwrap().unwrap(),
        next
    );
}

#[test]
fn a_late_trial_dispatch_cannot_claim_a_slot_and_a_fresh_intent_can() {
    let lab = Lab::new();
    let (doc, r, p) = prepared(&lab);
    let a = call(&doc, &r, &p[0], 1, 1);
    let b = &lab.broker;
    let mut samples = [BASE + 210, BASE + 45_000].into_iter();
    let refused = b.dispatch_trial_at(&a, || samples.next().unwrap()).unwrap();
    assert_eq!(refused.decision.answer.body.outcome, Outcome::Refused);
    assert!(refused.decision.award.is_none());
    assert_eq!(lookup(b, &a, &doc, &r, &p[0]).unwrap().unwrap(), refused);
    b.transact(|db| {
        let h = &a.request.hold.body;
        let sql = "SELECT EXISTS(SELECT 1 FROM managed_fences
                                WHERE pool=?1 AND epoch=?2 AND reservation=?3)
                AND NOT EXISTS(SELECT 1 FROM managed_attempts)
                AND NOT EXISTS(SELECT 1 FROM managed_slots WHERE state!='open' OR attempt>0)";
        let fenced: bool =
            db.query_row(sql, params![h.host.pool, h.epoch, h.reservation], |row| {
                row.get(0)
            })?;
        assert!(fenced);
        db.execute(
            "UPDATE owner_devices SET last_seen_s=?1",
            [BASE / 1000 + 46],
        )?;
        Ok(())
    })
    .unwrap();
    let next = call(&doc, &r, &p[0], 1, 2);
    let result = b.dispatch_trial_at(&next, || BASE + 46_100).unwrap();
    assert_eq!(result.decision.award.unwrap().task.shard, 0);
}

#[tokio::test]
async fn dispatch_is_allocation_only_even_if_the_inner_decision_is_presented_alone() {
    use hearth_client::managed::Ending;
    let lab = Lab::new();
    let b = &lab.broker;
    let (doc, r, p) = prepared(&lab);
    let poll = call(&doc, &r, &p[0], 1, 1);
    let d = b.dispatch_trial_at(&poll, || BASE + 205).unwrap().decision;
    assert!(d.authentic(&p[0].host, &poll.request));
    let reference = d.award.as_ref().unwrap().grant.body.reference();
    assert!(b.owner_attempt(&lab.owner, &reference).is_err());
    assert!(d.verify_own(&doc.plan, &p[0], &poll.request).is_none());
    let (proof, out) = receipt::valid(&doc.plan, &p[0], &poll.request, &d);
    assert!(
        b.current_at(&doc.plan, &p[0], &poll.request, &d, || BASE + 210)
            .is_err()
    );
    assert!(b.start_at(&proof.start(), || BASE + 222).is_err());
    assert!(b.accept_at(&proof, &out, || BASE + 260).await.is_err());
    let (end, surrender) = retire::interrupted(&d, 1, Ending::Interrupted);
    assert!(
        b.reconcile_at(&end, Some(&surrender), || BASE + 265)
            .is_err()
    );
    let (end, surrender) = retire::interrupted(&d, 1, Ending::NoStart);
    assert!(b.reconcile_at(&end, None, || BASE + 90_000).is_err());
    assert!(
        b.reconcile_at(&end, Some(&surrender), || BASE + 90_001)
            .unwrap()
    );
    assert!(b.owner_attempt(&lab.owner, &reference).is_err());
    assert_eq!(
        lookup(b, &poll, &doc, &r, &p[0]).unwrap().unwrap().decision,
        d
    );
}

#[test]
#[ignore = "measure isolated dispatch and lookup on ten thousand initially open shards"]
fn measure_trial_dispatch_over_ten_thousand_shards() {
    let l = Lab::new();
    let b = &l.broker;
    let (plan, p) = dispatch::pool(&l, 2, 40_000);
    let doc = trial::intent(&l, &plan, 71);
    let receipt = b.admit_trial_at(&doc, || BASE + 180).unwrap();
    assert!(receipt.body.admitted);
    assert_eq!(trial::counts(b), (1, 1, 1, 10_000));
    let poll = call(&doc, &receipt, &p[0], 1, 1);
    let time = std::time::Instant::now();
    let answer = b.dispatch_trial_at(&poll, || BASE + 200).unwrap();
    let allocation = time.elapsed();
    assert_eq!(answer.decision.award.as_ref().unwrap().task.shard, 0);
    let time = std::time::Instant::now();
    for _ in 1..=10 {
        assert_eq!(
            lookup(b, &poll, &doc, &receipt, &p[0]).unwrap().as_ref(),
            Some(&answer)
        );
    }
    let lookups = time.elapsed();
    let held = b
        .transact(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM managed_slots WHERE state='held'",
                [],
                |r| r.get::<_, u32>(0),
            )?)
        })
        .unwrap();
    assert_eq!(held, 1);
    assert_eq!(trial::counts(b), (1, 1, 1, 10_000));
    eprintln!("dispatch {allocation:?}, 10 exact lookups {lookups:?}");
}

#[test]
fn an_unrecorded_dispatch_cannot_change_the_slot_or_fence() {
    for name in [
        "managed_fences",
        "managed_attempts",
        "managed_polls",
        "trial_polls",
    ] {
        let l = Lab::new();
        let b = &l.broker;
        let (doc, r, p) = prepared(&l);
        let poll = call(&doc, &r, &p[0], 1, 1);
        b.transact(|db| {
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER skip BEFORE INSERT ON {name}
                BEGIN SELECT RAISE(IGNORE); END;"
            ))?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            b.dispatch_trial_at(&poll, || BASE + 210),
            Err(BrokerError::Storage(_))
        ));
        assert!(lookup(b, &poll, &doc, &r, &p[0]).unwrap().is_none());
        b.transact(|db| {
            let sql = "SELECT (SELECT count(*) FROM managed_fences)
                 + (SELECT count(*) FROM managed_attempts)
                 + (SELECT count(*) FROM managed_polls)
                 + (SELECT count(*) FROM trial_polls)
                 + (SELECT count(*) FROM managed_slots WHERE state!='open' OR attempt>0)";
            let n: u32 = db.query_row(sql, [], |row| row.get(0))?;
            assert_eq!(n, 0);
            db.execute_batch("DROP TRIGGER skip")?;
            Ok(())
        })
        .unwrap();
        let reply = b.dispatch_trial_at(&poll, || BASE + 211).unwrap();
        assert!(reply.matches(&poll, &doc, &r, &p[0]));
        assert!(reply.decision.award.is_some());
    }
}

#[test]
fn a_known_epoch_or_reservation_preserves_the_signed_refusal() {
    for reuse in [false, true] {
        let l = Lab::new();
        let b = &l.broker;
        let (doc, r, p) = prepared(&l);
        let poll = call(&doc, &r, &p[0], 1, 2);
        let h = &poll.request.hold.body;
        let reservation = if reuse {
            h.reservation.clone()
        } else {
            hash(99)
        };
        let epoch = if reuse { 1 } else { 3 };
        b.transact(|db| {
            db.execute(
                "INSERT INTO managed_fences(pool,epoch,reservation) VALUES(?1,?2,?3)",
                params![h.host.pool, epoch, reservation],
            )?;
            Ok(())
        })
        .unwrap();
        let value = b.dispatch_trial_at(&poll, || BASE + 220).unwrap();
        assert_eq!(value.decision.answer.body.outcome, Outcome::Refused);
        assert_eq!(lookup(b, &poll, &doc, &r, &p[0]).unwrap(), Some(value));
        let fresh = call(&doc, &r, &p[0], 1, 4);
        assert_eq!(
            b.dispatch_trial_at(&fresh, || BASE + 225)
                .unwrap()
                .decision
                .award
                .unwrap()
                .task
                .shard,
            0
        );
    }
}

#[test]
fn a_suspended_operator_can_reconcile_a_lost_reply_but_not_obtain_more_work() {
    use hearth_client::managed::Ending;
    let lab = Lab::new();
    let (doc, receipt, p) = prepared(&lab);
    let b = &lab.broker;
    let a = call(&doc, &receipt, &p[0], 1, 1);
    let previous = b.dispatch_trial_at(&a, || BASE + 200).unwrap();
    assert!(previous.decision.award.is_some());
    b.transact(|db| {
        assert_eq!(
            db.execute(
                "UPDATE members SET suspended=1 WHERE id=?1",
                [&lab.owner.member]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    let next = call(&doc, &receipt, &p[1], 2, 1);
    assert!(b.dispatch_trial_at(&next, || BASE + 211).is_err());
    assert!(lookup(b, &next, &doc, &receipt, &p[1]).unwrap().is_none());
    assert_eq!(
        lookup(b, &a, &doc, &receipt, &p[0]).unwrap().as_ref(),
        Some(&previous)
    );
    let (proof, surrender) = retire::interrupted(&previous.decision, 1, Ending::NoStart);
    assert!(
        b.reconcile_at(&proof, Some(&surrender), || BASE + 260)
            .unwrap()
    );
    assert_eq!(
        lookup(b, &a, &doc, &receipt, &p[0]).unwrap(),
        Some(previous)
    );
}

#[test]
fn a_stop_and_an_isolated_dispatch_serialize_across_controller_connections() {
    use hearth_client::managed::Ending;
    let lab = Lab::new();
    let (doc, r, p) = prepared(&lab);
    let b = &lab.broker;
    let other = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let poll = call(&doc, &r, &p[0], 1, 1);
    let gate = std::sync::Barrier::new(2);
    let first = std::thread::scope(|s| {
        let task = s.spawn(|| {
            gate.wait();
            other.dispatch_trial_at(&poll, || BASE + 240).unwrap()
        });
        gate.wait();
        stop::stop(&lab, 92, BASE + 240);
        task.join().unwrap()
    });
    assert_eq!(
        lookup(b, &poll, &doc, &r, &p[0]).unwrap().as_ref(),
        Some(&first)
    );
    let (_, targets) = stop::stored(&lab, 92).unwrap();
    let pin = &targets[0].0;
    if let Some(work) = &first.decision.award {
        assert_eq!(pin.grant, work.grant.body.reference());
        assert_eq!(pin.reservation, poll.request.hold.body.reservation);
        let (proof, surrender) = retire::interrupted(&first.decision, 1, Ending::NoStart);
        assert!(
            b.reconcile_at(&proof, Some(&surrender), || BASE + 280)
                .unwrap()
        );
    } else {
        assert_eq!(first.decision.answer.body.outcome, Outcome::Refused);
        assert!(pin.grant.is_empty() && pin.reservation.is_empty());
    }
    let next = call(&doc, &r, &p[1], 2, 1);
    let later = b.dispatch_trial_at(&next, || BASE + 300).unwrap();
    assert_eq!(later.decision.answer.body.outcome, Outcome::Refused);
    assert_eq!(lookup(b, &next, &doc, &r, &p[1]).unwrap(), Some(later));
}

#[test]
fn distribution_explains_the_original_selection_without_creating_any_grants() {
    use hearth_client::managed::trial::{Delay::*, Estimate};
    let lab = Lab::new();
    let (doc, r, p) = prepared(&lab);
    let b = &lab.broker;
    let estimates: Vec<_> = doc
        .plan
        .order
        .body
        .offers
        .iter()
        .map(|o| Estimate {
            offer: o.clone(),
            minimum_ms: 5_000,
        })
        .collect();
    let snapshot =
        |at, estimates: &[Estimate]| b.distribution_at(&doc, &r, estimates, || BASE + at);
    let initial = snapshot(200, &estimates).unwrap();
    let reasons = |s: &hearth_client::managed::trial::Distribution| {
        s.offers.iter().map(|entry| entry.delay).collect::<Vec<_>>()
    };
    assert_eq!((initial.open, initial.outstanding), (4, 0));
    assert_eq!(
        reasons(&initial),
        [AwaitingReservation, AwaitingReservation]
    );
    assert_eq!(snapshot(200, &estimates).unwrap(), initial);
    assert!(snapshot(179, &estimates).is_err());
    assert!(snapshot(201, &estimates[1..]).is_err());
    let mut changed = estimates.clone();
    changed.swap(0, 1);
    assert!(snapshot(201, &changed).is_err());
    changed.swap(0, 1);
    changed[0].minimum_ms = 0;
    assert!(snapshot(201, &changed).is_err());
    changed[0].minimum_ms = 60_000;
    assert_eq!(
        reasons(&snapshot(201, &changed).unwrap()),
        [TooShort, AwaitingReservation]
    );
    changed[0].minimum_ms = u64::MAX;
    assert_eq!(
        reasons(&snapshot(201, &changed).unwrap()),
        [TooShort, AwaitingReservation]
    );
    let mut bad = r.clone();
    bad.body.recorded_ms += 1;
    assert!(
        b.distribution_at(&doc, &bad, &estimates, || BASE + 202)
            .is_err()
    );
    let second = call(&doc, &r, &p[1], 2, 1);
    let assigned = b.dispatch_trial_at(&second, || BASE + 220).unwrap();
    assert_eq!(assigned.decision.award.unwrap().task.shard, 0);
    let partial = snapshot(225, &estimates).unwrap();
    assert_eq!((partial.open, partial.outstanding), (3, 1));
    assert_eq!(reasons(&partial), [AwaitingReservation, PoolBusy]);
    assert!(!partial.offers[0].occupied && partial.offers[1].occupied);
    let first = call(&doc, &r, &p[0], 1, 1);
    let assigned = b.dispatch_trial_at(&first, || BASE + 230).unwrap();
    assert_eq!(assigned.decision.award.unwrap().task.shard, 1);
    let full = snapshot(235, &estimates).unwrap();
    assert_eq!((full.open, full.outstanding), (2, 2));
    assert_eq!(reasons(&full), [PoolBusy, PoolBusy]);
    assert!(full.offers.iter().all(|row| row.occupied));
    let stale = snapshot(45_000, &estimates).unwrap();
    assert_eq!(reasons(&stale), [Stale, Stale]);
    assert!(stale.offers.iter().all(|row| row.occupied));
    let expired = snapshot(900_000, &estimates).unwrap();
    assert_eq!(reasons(&expired), [Expired, Expired]);
    assert!(expired.offers.iter().all(|row| row.occupied));
    assert_eq!((stale.open, stale.outstanding), (2, 2));
}

#[test]
fn reading_the_approved_selection_respects_revocation_and_rejects_a_different_archive() {
    use hearth_client::managed::trial::{Delay, Estimate};
    let lab = Lab::new();
    let (doc, r, p) = prepared(&lab);
    let b = &lab.broker;
    let estimates: Vec<_> = doc
        .plan
        .order
        .body
        .offers
        .iter()
        .map(|k| Estimate {
            offer: k.clone(),
            minimum_ms: 5000,
        })
        .collect();
    let inspect = || b.distribution_at(&doc, &r, &estimates, || BASE + 300);
    assert!(
        inspect()
            .unwrap()
            .offers
            .iter()
            .all(|v| v.delay == Delay::AwaitingReservation)
    );
    b.withdraw_permission_at(&p[0].host, &estimates[0].offer, || BASE + 280)
        .unwrap();
    let next = inspect().unwrap();
    assert_eq!(next.offers[0].delay, Delay::Unavailable);
    assert_eq!(next.offers[1].delay, Delay::AwaitingReservation);
    b.transact(|db| {
        assert_eq!(
            db.execute(
                "UPDATE managed_orders SET expires_ms=expires_ms-1 WHERE reference=?1",
                [&doc.intent().order]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    assert!(inspect().is_err());
}

#[test]
#[ignore = "measure distribution on ten thousand initially open shards"]
fn measure_trial_distribution_over_ten_thousand_shards() {
    use hearth_client::managed::trial::{Delay, Estimate};
    let l = Lab::new();
    let b = &l.broker;
    let (plan, p) = dispatch::pool(&l, 2, 40_000);
    let doc = trial::intent(&l, &plan, 71);
    let receipt = b.admit_trial_at(&doc, || BASE + 180).unwrap();
    assert!(receipt.body.admitted);
    let estimates: Vec<_> = doc
        .plan
        .order
        .body
        .offers
        .iter()
        .map(|key| Estimate {
            offer: key.clone(),
            minimum_ms: 30_000,
        })
        .collect();
    let sample = |pending, at, stage: &str| {
        let time = std::time::Instant::now();
        for _ in 0..10 {
            let snapshot = b
                .distribution_at(&doc, &receipt, &estimates, || at)
                .unwrap();
            assert_eq!(snapshot.open, pending);
            assert_eq!(snapshot.outstanding, 10_000 - pending);
            assert_eq!(snapshot.offers.len(), 2);
            let expected = if pending == 10_000 {
                Delay::AwaitingReservation
            } else {
                Delay::PoolBusy
            };
            assert!(snapshot.offers.iter().all(|row| row.delay == expected));
        }
        eprintln!(
            "10 reads over {pending} open shards ({stage}) {:?}",
            time.elapsed()
        );
    };
    sample(10_000, BASE + 300, "new");
    let mut replies = Vec::new();
    for (n, policy) in [1u8, 2].into_iter().zip(&p) {
        let answer = b
            .dispatch_trial_at(&call(&doc, &receipt, policy, n, 1), || BASE + 300)
            .unwrap();
        assert!(answer.decision.award.is_some());
        replies.push((n, answer.decision));
    }
    sample(9_998, BASE + 300, "held");
    for (n, reply) in replies {
        let (proof, s) = retire::interrupted(&reply, n, hearth_client::managed::Ending::NoStart);
        assert!(b.reconcile_at(&proof, Some(&s), || BASE + 360).unwrap());
    }
    sample(10_000, BASE + 375, "two returns");
    let next = call(&doc, &receipt, &p[1], 2, 2);
    let start = std::time::Instant::now();
    let issued = b.dispatch_trial_at(&next, || BASE + 400).unwrap();
    let elapsed = start.elapsed();
    let a = &issued.decision.award.unwrap().grant.body;
    assert_eq!((a.shard, a.attempt), (0, 2));
    eprintln!("dispatch after returns {elapsed:?}");
    assert_eq!(trial::counts(b), (1, 1, 1, 10_000));
}

#[test]
fn distribution_rechecks_each_held_assignment_even_if_the_counts_are_unchanged() {
    use hearth_client::managed::trial::Estimate;
    for swap in ["slot", "pool", "order", "attempt", "shard"] {
        let lab = Lab::new();
        let (doc, receipt, p) = prepared(&lab);
        let b = &lab.broker;
        let estimates: Vec<_> = doc
            .plan
            .order
            .body
            .offers
            .iter()
            .map(|key| Estimate {
                offer: key.clone(),
                minimum_ms: 5000,
            })
            .collect();
        let decision = b
            .dispatch_trial_at(&call(&doc, &receipt, &p[0], 1, 1), || BASE + 220)
            .unwrap();
        assert!(decision.decision.award.is_some());
        let inspect = || b.distribution_at(&doc, &receipt, &estimates, || BASE + 230);
        let fresh = inspect().unwrap();
        assert_eq!((fresh.open, fresh.outstanding), (3, 1));
        b.transact(|db| {
            let changes = match swap {
                "slot" => db.execute(
                    "UPDATE managed_slots
                  SET state=CASE shard WHEN 0 THEN 'open' ELSE 'held' END
                  WHERE shard IN (0,1)",
                    [],
                )?,
                "pool" => db.execute("UPDATE managed_attempts SET pool=?1", [&p[1].host.pool])?,
                "order" => db.execute("UPDATE managed_orders SET request=?1", [id(244)])?,
                "attempt" => db.execute(
                    "UPDATE managed_slots SET attempt=attempt+1 WHERE state='held'",
                    [],
                )?,
                "shard" => db.execute("UPDATE managed_slots SET shard=9 WHERE shard=2", [])?,
                _ => unreachable!(),
            };
            assert_eq!(changes, if swap == "slot" { 2 } else { 1 });
            Ok(())
        })
        .unwrap();
        assert!(inspect().is_err(), "inconsistent {swap}");
    }
}

fn distribution(
    b: &Broker,
    doc: &Admission,
    receipt: &Signed<Receipt>,
    at: i64,
) -> hearth_client::managed::trial::Distribution {
    use hearth_client::managed::trial::Estimate;
    let estimates: Vec<_> = doc
        .plan
        .order
        .body
        .offers
        .iter()
        .map(|key| Estimate {
            offer: key.clone(),
            minimum_ms: 5000,
        })
        .collect();
    b.distribution_at(doc, receipt, &estimates, || at).unwrap()
}

#[test]
fn an_intake_stop_never_hides_an_outstanding_pool() {
    use hearth_client::managed::{Ending, trial::Delay::*};
    let lab = Lab::new();
    let (doc, receipt, p) = prepared(&lab);
    let b = &lab.broker;
    let reply = b
        .dispatch_trial_at(&call(&doc, &receipt, &p[0], 1, 1), || BASE + 220)
        .unwrap();
    let observe = |t| distribution(b, &doc, &receipt, BASE + t);
    let assigned = observe(221);
    assert_eq!(assigned.offers[0].delay, PoolBusy);
    assert!(assigned.offers[0].occupied);
    assert_eq!(stop::stop(&lab, 76, BASE + 222).len(), 2);
    let stopped = observe(223);
    assert_eq!(stopped.outstanding, 1);
    assert_eq!(stopped.offers[0].delay, StopRequested);
    assert!(stopped.offers[0].occupied);
    assert_eq!(stopped.offers[1].delay, StopRequested);
    assert!(!stopped.offers[1].occupied);
    super::cessation::acknowledge(&lab, 1);
    let closed = observe(224);
    assert!(closed.offers[0].occupied);
    assert_eq!(closed.offers[0].delay, IntakeClosed);
    assert_eq!(closed.outstanding, 1);
    let (proof, release) = retire::interrupted(&reply.decision, 1, Ending::NoStart);
    assert!(
        b.reconcile_at(&proof, Some(&release), || BASE + 280)
            .unwrap()
    );
    let free = observe(290);
    assert_eq!((free.open, free.outstanding), (4, 0));
    assert!(!free.offers[0].occupied);
    assert_eq!(free.offers[0].delay, IntakeClosed);
}

#[test]
fn the_explanation_and_the_second_device_agree_on_order_and_owner_limits() {
    use hearth_client::managed::trial::Delay::*;
    for (limit, member, reason, answer) in [
        (1, 3, OrderLimit, Outcome::Waiting),
        (2, 1, OwnerBusy, Outcome::Waiting),
        (2, 2, AwaitingReservation, Outcome::Granted),
    ] {
        let mut lab = Lab::new();
        lab.broker.config.policy.max_leases_per_worker = member;
        let (mut plan, p) = dispatch::pool(&lab, 2, 16);
        plan.order.body.limit = limit;
        plan.order = plan.order.body.sign(&key(2)).unwrap();
        let doc = trial::intent(&lab, &plan, 71);
        let b = &lab.broker;
        let receipt = b.admit_trial_at(&doc, || BASE + 180).unwrap();
        assert!(receipt.body.admitted);
        let send = |i: usize, t| {
            b.dispatch_trial_at(&call(&doc, &receipt, &p[i], i as u8 + 1, 1), || BASE + t)
                .unwrap()
                .decision
                .answer
                .body
                .outcome
        };
        assert_eq!(send(0, 210), Outcome::Granted);
        let observed = distribution(b, &doc, &receipt, BASE + 220);
        assert!(observed.offers[0].occupied);
        assert!(!observed.offers[1].occupied);
        assert_eq!(observed.offers[1].delay, reason);
        assert_eq!(send(1, 230), answer);
        assert_eq!(
            distribution(b, &doc, &receipt, BASE + 240).outstanding,
            member.min(limit)
        );
    }
}
