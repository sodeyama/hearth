use super::*;
use hearth_client::managed::{
    Ending,
    view::{Inspect, Page, Phase, Readout},
};

fn page(b: &Broker, doc: &Admission, at: i64) -> Result<Page> {
    let i = doc.intent();
    let query = Inspect::Status {
        job: i.job.clone(),
        from: 0,
    };
    let report = b.transact(|db| b.observe_managed(db, &i.owner, &query, at))?;
    let Readout::Status { page } = report.data else {
        panic!()
    };
    Ok(page)
}

fn retire_first(lab: &Lab, n: u8) -> (Admission, Signed<Receipt>, Vec<Policy>) {
    let (doc, receipt, p) = prepared(lab);
    let b = &lab.broker;
    for j in 1..=n {
        let index = usize::from(j - 1) % 2;
        let device = index as u8 + 1;
        let poll = call(&doc, &receipt, &p[index], device, j);
        let t = BASE + 100 * i64::from(j) + 120;
        let answer = b.dispatch_trial_at(&poll, || t).unwrap();
        let grant = &answer.decision.award.as_ref().unwrap().grant.body;
        assert_eq!((grant.shard, grant.attempt), (0, u32::from(j)));
        let (proof, s) = retire::interrupted(&answer.decision, device, Ending::NoStart);
        assert!(b.reconcile_at(&proof, Some(&s), || t + 50).unwrap());
        assert_eq!(b.dispatch_trial_at(&poll, || t + 60).unwrap(), answer);
    }
    (doc, receipt, p)
}

fn restart(lab: &Lab, cutoff: u32) -> Broker {
    let mut cfg = lab.broker.config.clone();
    cfg.policy.max_failed_attempts = cutoff;
    let active = Broker::open(cfg).unwrap().with_device_control().unwrap();
    active.serving_audience().unwrap();
    active
}

#[test]
fn a_lower_failure_ceiling_on_restart_skips_exhausted_work_without_resetting_its_history() {
    for (cap, next, attempt, blocked) in [(5, 0, 3, false), (4, 1, 1, true)] {
        let lab = Lab::new();
        let (doc, r, p) = retire_first(&lab, 2);
        let b = restart(&lab, cap);
        let poll = call(&doc, &r, &p[0], 1, 3);
        let answer = b.dispatch_trial_at(&poll, || BASE + 420).unwrap();
        let assigned = &answer.decision.award.as_ref().unwrap().grant.body;
        assert_eq!((assigned.shard, assigned.attempt), (next, attempt));
        let state = page(&b, &doc, BASE + 430).unwrap();
        let view = distribution(&b, &doc, &r, BASE + 430);
        assert_eq!(state.counts.held, 1);
        assert_eq!(state.counts.exhausted, u32::from(blocked));
        assert_eq!(state.counts.open, 3 - u32::from(blocked));
        assert_eq!(view.open, state.counts.open);
        assert_eq!(view.outstanding, 1);
        drop(b);
        let restored = restart(&lab, 5);
        assert_eq!(page(&restored, &doc, BASE + 430).unwrap(), state);
        assert_eq!(
            restored.dispatch_trial_at(&poll, || BASE + 440).unwrap(),
            answer
        );
    }
}

#[test]
fn a_return_from_the_old_controller_cannot_grant_an_extra_retry() {
    let lab = Lab::new();
    let (doc, r, p) = retire_first(&lab, 1);
    let old = &lab.broker;
    let request = call(&doc, &r, &p[1], 2, 2);
    let held = old.dispatch_trial_at(&request, || BASE + 320).unwrap();
    let b = restart(&lab, 4);
    let waiting = page(&b, &doc, BASE + 340).unwrap();
    assert_eq!(waiting.counts.held, 1);
    assert_eq!(waiting.rows[0].phase, Phase::Assigned);
    let (proof, s) = retire::interrupted(&held.decision, 2, Ending::NoStart);
    assert!(old.reconcile_at(&proof, Some(&s), || BASE + 370).unwrap());
    let state = page(&b, &doc, BASE + 380).unwrap();
    assert_eq!(state.rows[0].phase, Phase::Exhausted);
    assert_eq!((state.counts.open, state.counts.exhausted), (3, 1));
    let view = distribution(&b, &doc, &r, BASE + 380);
    assert_eq!((view.open, view.outstanding), (3, 0));
    let next = call(&doc, &r, &p[0], 1, 3);
    let issued = b.dispatch_trial_at(&next, || BASE + 390).unwrap();
    let g = &issued.decision.award.unwrap().grant.body;
    assert_eq!((g.shard, g.attempt), (1, 1));
    assert_eq!(b.dispatch_trial_at(&request, || BASE + 400).unwrap(), held);
}

#[test]
fn serving_a_lower_ceiling_binds_existing_connections_but_registration_alone_does_not() {
    let lab = Lab::new();
    let (doc, r, p) = retire_first(&lab, 1);
    let old = &lab.broker;
    let poll = call(&doc, &r, &p[1], 2, 2);
    let answer = old.dispatch_trial_at(&poll, || BASE + 320).unwrap();
    let mut cfg = old.config.clone();
    cfg.policy.max_failed_attempts = 2;
    let registration = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let active = restart(&lab, 4);
    let (proof, s) = retire::interrupted(&answer.decision, 2, Ending::NoStart);
    assert!(old.reconcile_at(&proof, Some(&s), || BASE + 370).unwrap());
    let view = page(old, &doc, BASE + 375).unwrap();
    assert_eq!(view.rows[0].phase, Phase::Exhausted);
    assert_eq!(view, page(&active, &doc, BASE + 375).unwrap());
    let later = call(&doc, &r, &p[0], 1, 3);
    let next = old.dispatch_trial_at(&later, || BASE + 390).unwrap();
    let g = &next.decision.award.as_ref().unwrap().grant.body;
    assert_eq!((g.shard, g.attempt), (1, 1));
    let (proof, s) = retire::interrupted(&next.decision, 1, Ending::NoStart);
    drop(registration);
    assert!(
        active
            .reconcile_at(&proof, Some(&s), || BASE + 420)
            .unwrap()
    );
    let after = page(old, &doc, BASE + 430).unwrap();
    assert_eq!(after.rows[1].phase, Phase::Retry);
    let latest = restart(&lab, 5);
    assert_eq!(page(&latest, &doc, BASE + 430).unwrap(), after);
    assert_eq!(old.dispatch_trial_at(&later, || BASE + 440).unwrap(), next);
}

#[test]
fn registering_under_a_stricter_policy_does_not_retire_any_open_shard() {
    let lab = Lab::new();
    let (doc, r, p) = retire_first(&lab, 2);
    let mut cfg = lab.broker.config.clone();
    cfg.policy.max_failed_attempts = 2;
    let registration = Broker::open(cfg.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let passive = Broker::open(cfg).unwrap();
    passive.serving_audience().unwrap();
    assert_eq!(
        page(&registration, &doc, BASE + 390).unwrap().counts.open,
        3
    );
    let b = &lab.broker;
    assert_eq!(page(b, &doc, BASE + 390).unwrap().counts.open, 4);
    let next = call(&doc, &r, &p[0], 1, 3);
    let award = b
        .dispatch_trial_at(&next, || BASE + 395)
        .unwrap()
        .decision
        .award
        .unwrap();
    assert_eq!((award.grant.body.shard, award.grant.body.attempt), (0, 3));
}

#[test]
fn an_inactive_retry_policy_preserves_exact_replays_but_cannot_issue_an_attempt() {
    use hearth_client::managed::trial::Estimate;
    let lab = Lab::new();
    let (doc, r, p) = retire_first(&lab, 1);
    let old = &lab.broker;
    let poll = call(&doc, &r, &p[0], 1, 1);
    let stored = old.dispatch_trial_at(&poll, || BASE + 300).unwrap();
    old.transact(|db| {
        assert_eq!(
            db.execute(
                "UPDATE controller_audience SET owner_attempt_limit=NULL",
                []
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    let dormant = Broker::open(old.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert_eq!(
        dormant.dispatch_trial_at(&poll, || BASE + 310).unwrap(),
        stored
    );
    let fresh = call(&doc, &r, &p[1], 2, 2);
    let estimates = doc
        .plan
        .order
        .body
        .offers
        .iter()
        .map(|offer| Estimate {
            offer: offer.clone(),
            minimum_ms: 5000,
        })
        .collect::<Vec<_>>();
    assert!(old.dispatch_trial_at(&fresh, || BASE + 315).is_err());
    assert!(
        old.distribution_at(&doc, &r, &estimates, || BASE + 315)
            .is_err()
    );
    assert!(page(old, &doc, BASE + 315).is_err());
    assert!(lookup(&dormant, &fresh, &doc, &r, &p[1]).unwrap().is_none());
    dormant.serving_audience().unwrap();
    assert_eq!(page(old, &doc, BASE + 320).unwrap().counts.open, 4);
    let reply = old.dispatch_trial_at(&fresh, || BASE + 330).unwrap();
    assert_eq!(reply.decision.award.unwrap().grant.body.attempt, 2);
}

#[test]
fn an_open_trial_shard_requires_its_previous_never_started_return_before_reassignment() {
    use hearth_client::managed::trial::Estimate;
    for fault in [
        "worker_key",
        "enforcer_key",
        "ending",
        "bytes",
        "release",
        "surrender",
        "time",
        "before",
        "attempt",
        "expired",
        "start",
        "gap",
        "zero",
    ] {
        let lab = Lab::new();
        let (doc, r, p) = retire_first(&lab, 1);
        let b = &lab.broker;
        let poll = call(&doc, &r, &p[1], 2, 2);
        let estimates = doc
            .plan
            .order
            .body
            .offers
            .iter()
            .map(|offer| Estimate {
                offer: offer.clone(),
                minimum_ms: 5000,
            })
            .collect::<Vec<_>>();
        let view = |at| b.distribution_at(&doc, &r, &estimates, || at);
        let healthy = page(b, &doc, BASE + 300).unwrap();
        assert_eq!(healthy.rows[0].phase, Phase::Retry);
        assert_eq!(view(BASE + 300).unwrap().open, 4);
        let saved = b
            .transact(|db| {
                let bytes: Vec<u8> =
                    db.query_row("SELECT release FROM managed_attempts", [], |r| r.get(0))?;
                let changes = match fault {
                    "bytes" => {
                        let mut changed = bytes.clone();
                        changed.push(b' ');
                        db.execute("UPDATE managed_attempts SET release=?1", [changed])?
                    }
                    "worker_key" | "enforcer_key" | "ending" => {
                        use hearth_client::managed::{Handback, Surrender};
                        let (mut h, mut s): (Signed<Handback>, Signed<Surrender>) =
                            serde_json::from_slice(&bytes).unwrap();
                        match fault {
                            "worker_key" => s = s.body.sign(&key(5)).unwrap(),
                            "enforcer_key" => h = h.body.sign(&key(52)).unwrap(),
                            "ending" => {
                                h.body.ending = Ending::Interrupted;
                                h.body.unit = hash(91);
                                h = h.body.sign(&key(51)).unwrap();
                                s.body.handback = h.body.reference();
                                s = s.body.sign(&key(4)).unwrap();
                            }
                            _ => unreachable!(),
                        }
                        db.execute(
                            "UPDATE managed_attempts SET release=?1",
                            [serde_json::to_vec(&(h, s)).unwrap()],
                        )?
                    }
                    "release" => db.execute("UPDATE managed_attempts SET release=X'00'", [])?,
                    "surrender" => {
                        let mut record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                        record[1] = serde_json::Value::Null;
                        db.execute(
                            "UPDATE managed_attempts SET release=?1",
                            [serde_json::to_vec(&record).unwrap()],
                        )?
                    }
                    "time" => {
                        db.execute("UPDATE managed_attempts SET returned_ms=?1", [BASE + 500])?
                    }
                    "before" => {
                        db.execute("UPDATE managed_attempts SET returned_ms=?1", [BASE + 245])?
                    }
                    "attempt" => {
                        db.execute("UPDATE managed_slots SET attempt=2 WHERE shard=0", [])?
                    }
                    "expired" => db.execute("UPDATE managed_attempts SET state='expired'", [])?,
                    "start" => db.execute(
                        "INSERT INTO managed_starts SELECT lease,1,2,X'00' FROM managed_attempts",
                        [],
                    )?,
                    "gap" => db.execute("UPDATE managed_attempts SET attempt=2", [])?,
                    "zero" => db.execute("UPDATE managed_slots SET attempt=0 WHERE shard=0", [])?,
                    _ => unreachable!(),
                };
                assert_eq!(changes, 1);
                Ok(bytes)
            })
            .unwrap();
        let reboot = restart(&lab, 5);
        assert!(
            reboot.dispatch_trial_at(&poll, || BASE + 320).is_err(),
            "assignment {fault}"
        );
        assert!(view(BASE + 320).is_err(), "distribution {fault}");
        assert!(page(&reboot, &doc, BASE + 320).is_err(), "status {fault}");
        assert!(lookup(&reboot, &poll, &doc, &r, &p[1]).unwrap().is_none());
        b.transact(|db| {
            db.execute("DELETE FROM managed_starts", [])?;
            db.execute("UPDATE managed_slots SET attempt=1 WHERE shard=0", [])?;
            let rows = db.execute(
                "UPDATE managed_attempts SET state='surrendered',attempt=1,
                 returned_ms=?1,release=?2",
                params![BASE + 270, saved],
            )?;
            assert_eq!(rows, 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(view(BASE + 330).unwrap().open, 4);
        assert_eq!(page(&reboot, &doc, BASE + 330).unwrap(), healthy);
        let retry = reboot.dispatch_trial_at(&poll, || BASE + 330).unwrap();
        let g = &retry.decision.award.unwrap().grant.body;
        assert_eq!((g.shard, g.attempt), (0, 2));
    }
}

#[test]
fn a_partial_policy_change_rolls_back_the_ceiling_and_the_open_shards() {
    for fault in [
        "CREATE TRIGGER failed BEFORE UPDATE OF state ON managed_slots
         WHEN OLD.shard=0 AND NEW.state='closed' BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER failed AFTER UPDATE OF owner_attempt_limit ON controller_audience
         WHEN NEW.owner_attempt_limit=1 BEGIN
            UPDATE controller_audience SET owner_attempt_limit=2;
         END;",
    ] {
        let lab = Lab::new();
        let (doc, r, _) = retire_first(&lab, 1);
        let original = &lab.broker;
        let prior = page(original, &doc, BASE + 310).unwrap();
        let mut cfg = original.config.clone();
        cfg.policy.max_failed_attempts = 2;
        let lower = Broker::open(cfg).unwrap().with_device_control().unwrap();
        lower
            .transact(|db| {
                db.execute_batch(fault)?;
                Ok(())
            })
            .unwrap();
        assert!(lower.serving_audience().is_err());
        assert_eq!(page(original, &doc, BASE + 310).unwrap(), prior);
        assert_eq!(distribution(original, &doc, &r, BASE + 310).open, 4);
        original
            .transact(|db| {
                assert_eq!(original.active_attempt_limit(db)?, 3);
                db.execute_batch("DROP TRIGGER failed")?;
                Ok(())
            })
            .unwrap();
        lower.serving_audience().unwrap();
        let closed = page(original, &doc, BASE + 320).unwrap();
        assert_eq!(closed.rows[0].phase, Phase::Exhausted);
        assert_eq!(closed.counts.open, 3);
        let restored = restart(&lab, 5);
        assert_eq!(page(&restored, &doc, BASE + 320).unwrap(), closed);
    }
}
