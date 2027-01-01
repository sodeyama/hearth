use super::*;
use hearth_client::managed::{
    OwnerPlan,
    trial::{Admission, Intent, Review, Support},
};
const DECISION: i64 = BASE + 180;

pub(super) fn intent(lab: &Lab, plan: &OwnerPlan, request: u8) -> Admission {
    revised(lab, plan, request, 4)
}
fn revised(lab: &Lab, plan: &OwnerPlan, request: u8, revision: u32) -> Admission {
    with_review(lab, plan, request, revision, 73)
}
fn with_review(lab: &Lab, plan: &OwnerPlan, request: u8, revision: u32, proposal: u8) -> Admission {
    let mut scoped = plan.clone();
    let mut order = scoped.order.body;
    let pins = order
        .offers
        .iter()
        .map(|r| order.runtime_for(r).unwrap().to_string())
        .collect();
    order.runtime = hearth_client::managed::OrderRuntime::Isolated { isolated: pins };
    scoped.order = order.sign(&key(2)).unwrap();
    let plan = &scoped;
    let i = Intent::prepare(
        plan,
        Review {
            proposal: id(proposal),
            revision,
            prepared_ms: BASE,
            deadline_ms: BASE + 200_000,
        },
        id(request),
        BASE + 160,
    )
    .unwrap();
    let pin = lab.broker.control_key.as_ref().unwrap();
    let mut support = vec![Support::attest(&i, plan, pin, BASE + 161).unwrap()];
    for n in 0..plan.offers.len() {
        support.push(Support::attest(&i, plan, &key(4 + n as u8), BASE + 162).unwrap());
    }
    let approval = i.reference();
    Admission::approve(i, plan.clone(), support, &approval, &key(2), BASE + 165).unwrap()
}

pub(super) fn counts(b: &Broker) -> (u32, u32, u32, u32) {
    b.transact(|db| {
        Ok(db.query_row(
            "SELECT (SELECT COUNT(*) FROM trial_admissions),
        (SELECT COUNT(*) FROM managed_jobs),(SELECT COUNT(*) FROM managed_orders),
        (SELECT COUNT(*) FROM managed_slots)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?)
    })
    .unwrap()
}

#[test]
fn duplicate_delivery_and_reopening_recover_one_result() {
    let lab = Lab::new();
    let (plan, _) = queue::prepare(&lab, 2, 16);
    let request = intent(&lab, &plan, 71);
    let b = &lab.broker;
    let other = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let pending = request.inquire(&key(2), id(70), BASE + 170).unwrap();
    let absent = b.lookup_trial_at(&pending, || BASE + 171).unwrap();
    assert!(absent.answers(&request, &pending, BASE + 172));
    assert!(absent.body.receipt.is_none());
    let gate = std::sync::Barrier::new(2);
    let send = |home: &Broker| {
        gate.wait();
        home.admit_trial_at(&request, || DECISION).unwrap()
    };
    let (a, c) = std::thread::scope(|scope| {
        let left = scope.spawn(|| send(b));
        let right = scope.spawn(|| send(&other));
        (left.join().unwrap(), right.join().unwrap())
    });
    assert_eq!(a, c);
    assert!(a.matches(&request) && a.body.admitted);
    assert_eq!(counts(b), (1, 1, 1, plan.verified().unwrap().shards()));
    drop(other);
    let different = revised(&lab, &plan, 71, 5);
    assert!(matches!(
        b.admit_trial_at(&different, || DECISION + 1),
        Err(BrokerError::Conflict(_))
    ));
    let dispute = different.inquire(&key(2), id(87), DECISION + 2).unwrap();
    assert!(b.lookup_trial_at(&dispute, || DECISION + 2).is_err());
    assert_eq!(counts(b), (1, 1, 1, plan.verified().unwrap().shards()));
    let conflict = intent(&lab, &plan, 72);
    let refusal = b.admit_trial_at(&conflict, || DECISION + 1).unwrap();
    assert!(!refusal.body.admitted && refusal.matches(&conflict));
    assert_eq!(counts(b), (2, 1, 1, plan.verified().unwrap().shards()));
    let cfg = lab.broker.config.clone();
    drop(lab.broker);
    let reopened = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let now = request.intent().expires + 20_000;
    let q = request.inquire(&key(2), id(89), now).unwrap();
    let answer = reopened.lookup_trial_at(&q, || now).unwrap();
    assert!(answer.answers(&request, &q, now));
    assert_eq!(answer.body.receipt, Some(a.clone()));
    assert!(reopened.lookup_trial_at(&pending, || now).is_err());
    assert_eq!(
        reopened
            .admit_trial_at(&request, || panic!("no new disposition"))
            .unwrap(),
        a
    );
}

#[test]
fn the_first_policy_refusal_survives_a_return_to_availability() {
    let lab = Lab::new();
    let (plan, _) = queue::prepare(&lab, 1, 4);
    let request = intent(&lab, &plan, 71);
    let b = &lab.broker;
    let seen = |at: Option<i64>| {
        b.transact(|db| {
            db.execute("UPDATE owner_devices SET last_seen_s=?1", [at])?;
            Ok(())
        })
        .unwrap()
    };
    seen(None);
    let r = b.admit_trial_at(&request, || DECISION).unwrap();
    assert!(r.matches(&request) && !r.body.admitted);
    seen(Some(BASE / 1000));
    assert_eq!(r, b.admit_trial_at(&request, || DECISION + 20).unwrap());
    assert_eq!(counts(b), (1, 0, 0, 0));
    assert!(b.enqueue_at(&plan, || DECISION + 21).is_err());
}

#[test]
fn an_error_persisting_the_receipt_leaves_neither_slots_nor_a_decision() {
    let lab = Lab::new();
    let (plan, _) = queue::prepare(&lab, 1, 4);
    let request = intent(&lab, &plan, 71);
    let b = &lab.broker;
    b.transact(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER interrupt BEFORE INSERT ON trial_admissions
        BEGIN SELECT RAISE(ABORT,'simulated disk error'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        b.admit_trial_at(&request, || DECISION),
        Err(BrokerError::Database(_))
    ));
    assert_eq!(counts(b), (0, 0, 0, 0));
    let q = request.inquire(&key(2), id(87), DECISION + 50).unwrap();
    assert!(
        b.lookup_trial_at(&q, || DECISION + 50)
            .unwrap()
            .body
            .receipt
            .is_none()
    );
}

#[test]
fn account_suspension_keeps_prior_receipts_available_only_to_the_same_owner() {
    let lab = Lab::new();
    let (plan, _) = dispatch::pool(&lab, 2, 16);
    let b = &lab.broker;
    let yes = intent(&lab, &plan, 71);
    let no = intent(&lab, &plan, 72);
    let unsent = intent(&lab, &plan, 74);
    let approved = b.admit_trial_at(&yes, || DECISION).unwrap();
    let refused = b.admit_trial_at(&no, || DECISION + 1).unwrap();
    assert!(approved.body.admitted && !refused.body.admitted);
    let before = counts(b);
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
    let read = |doc: &Admission, n| {
        let q = doc.inquire(&key(2), id(n), DECISION + 10).unwrap();
        b.lookup_trial_at(&q, || DECISION + 11).map(|answer| {
            assert!(answer.answers(doc, &q, DECISION + 12));
            answer.body.receipt
        })
    };
    for (doc, expected, n) in [(&yes, approved, 90), (&no, refused, 91)] {
        let saved = read(doc, n).unwrap().unwrap();
        assert_eq!(saved, expected);
        assert_eq!(
            b.admit_trial_at(doc, || panic!("already recorded"))
                .unwrap(),
            expected
        );
    }
    assert!(b.admit_trial_at(&unsent, || DECISION + 15).is_err());
    assert!(read(&unsent, 92).is_err());
    assert_eq!(counts(b), before);
    b.transact(|db| {
        assert_eq!(
            db.execute(
                "UPDATE members SET public_key=?1 WHERE id=?2",
                params![key(93).public_key(), lab.owner.member]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    assert!(read(&yes, 94).is_err());
    assert!(b.admit_trial_at(&yes, || DECISION + 16).is_err());
    assert_eq!(counts(b), before);
}

#[test]
fn stale_contact_and_expiration_before_a_decision_leave_no_slots() {
    for final_ms in [BASE + 45_000, BASE + 200_000] {
        let lab = Lab::new();
        let (plan, _) = queue::prepare(&lab, 2, 8);
        let request = intent(&lab, &plan, 71);
        let mut times = [DECISION, final_ms].into_iter();
        let receipt = lab
            .broker
            .admit_trial_at(&request, || times.next().unwrap())
            .unwrap();
        assert!(receipt.matches(&request) && !receipt.body.admitted);
        assert_eq!(receipt.body.recorded_ms, final_ms);
        assert_eq!(counts(&lab.broker), (1, 0, 0, 0));
    }
}

#[test]
fn a_reversed_clock_must_not_manufacture_a_refusal() {
    let lab = Lab::new();
    let (plan, _) = queue::prepare(&lab, 1, 8);
    let request = intent(&lab, &plan, 71);
    let mut times = [DECISION, DECISION - 1].into_iter();
    assert!(
        lab.broker
            .admit_trial_at(&request, || times.next().unwrap())
            .is_err()
    );
    assert_eq!(counts(&lab.broker), (0, 0, 0, 0));
}

#[test]
fn a_pre_admission_poll_cannot_take_a_trial_shard() {
    let l = Lab::new();
    let b = &l.broker;
    let (plan, p) = dispatch::pool(&l, 1, 4);
    let doc = intent(&l, &plan, 71);
    assert!(b.admit_trial_at(&doc, || DECISION).unwrap().body.admitted);
    assert!(b.enqueue_at(&plan, || DECISION + 5).is_err());
    let old = dispatch::request(&p[0], 1, 1);
    assert!(b.poll_at(&old, || BASE + 210).is_err());
    let epochs: i64 = b
        .transact(|db| Ok(db.query_row("SELECT COUNT(*) FROM managed_fences", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(epochs, 0);
    assert_eq!(counts(b), (1, 1, 1, 1));
}

#[test]
fn a_rejected_attempt_cannot_remove_an_existing_legacy_job_or_buy_its_offer() {
    let l = Lab::new();
    let b = &l.broker;
    let (plan, p) = dispatch::pool(&l, 1, 4);
    assert!(b.enqueue_at(&plan, || BASE + 170).unwrap());
    let doc = intent(&l, &plan, 71);
    assert!(!b.admit_trial_at(&doc, || DECISION).unwrap().body.admitted);
    assert!(!b.enqueue_at(&plan, || BASE + 182).unwrap());
    assert!(
        b.poll_at(&dispatch::request(&p[0], 1, 1), || BASE + 210)
            .unwrap()
            .award
            .is_some()
    );
    assert_eq!(counts(b), (1, 1, 1, 1));
}

#[test]
fn a_refused_order_id_is_spent_even_when_the_job_and_draft_change() {
    use hearth_client::{auth::manifest_payload, managed::ApprovedJob};
    let l = Lab::new();
    let b = &l.broker;
    let (mut plan, policies) = dispatch::pool(&l, 1, 4);
    let original = intent(&l, &plan, 71);
    let seen = |value: Option<i64>| {
        b.transact(|db| {
            db.execute("UPDATE owner_devices SET last_seen_s=?1", [value])?;
            Ok(())
        })
        .unwrap()
    };
    seen(None);
    assert!(
        !b.admit_trial_at(&original, || DECISION)
            .unwrap()
            .body
            .admitted
    );
    seen(Some(BASE / 1000));
    plan.manifest.push('\n');
    plan.signature = key(2).sign(&manifest_payload("home.example", &plan.manifest));
    let job = ApprovedJob::verify(&plan.manifest, &plan.signature, &l.owner).unwrap();
    let mut order = plan.order.body.clone();
    order.job = job.id().into();
    order.manifest = job.digest().into();
    plan.order = order
        .sign_for(&key(2), &job, &plan.offers, Some(&plan.salt), &policies)
        .unwrap();
    assert_ne!(job.id(), original.intent().job);
    let next = with_review(&l, &plan, 72, 4, 74);
    assert!(b.enqueue_at(&plan, || DECISION + 3).is_err());
    assert!(
        !b.admit_trial_at(&next, || DECISION + 4)
            .unwrap()
            .body
            .admitted
    );
    assert_eq!(counts(b), (2, 0, 0, 0));
}

#[test]
#[ignore = "manual admission and recovery timings over ten thousand open shards"]
fn measure_trial_recovery_over_ten_thousand_shards() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, _) = queue::prepare(&lab, 2, 40_000);
    let doc = intent(&lab, &plan, 71);
    let start = std::time::Instant::now();
    let receipt = b.admit_trial_at(&doc, || DECISION).unwrap();
    let initial = start.elapsed();
    assert!(receipt.body.admitted);
    assert_eq!(counts(b), (1, 1, 1, 10_000));
    let start = std::time::Instant::now();
    for n in 1..=10 {
        let q = doc.inquire(&key(2), id(n), DECISION + 100).unwrap();
        let r = b.lookup_trial_at(&q, || DECISION + 200).unwrap();
        assert!(r.answers(&doc, &q, DECISION + 300));
        assert_eq!(r.body.receipt.as_ref(), Some(&receipt));
    }
    eprintln!(
        "admission {initial:?}, 10 authenticated recoveries {:?}",
        start.elapsed()
    );
    assert_eq!(counts(b), (1, 1, 1, 10_000));
}

#[test]
fn a_missing_write_cannot_admit_an_unrecoverable_job() {
    for table in [
        "managed_jobs",
        "managed_slots",
        "managed_orders",
        "managed_candidates",
        "trial_admissions",
    ] {
        let lab = Lab::new();
        let (plan, _) = queue::prepare(&lab, 2, 8);
        let doc = intent(&lab, &plan, 71);
        let b = &lab.broker;
        b.transact(|db| {
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER skip BEFORE INSERT ON {table}
                BEGIN SELECT RAISE(IGNORE); END;"
            ))?;
            Ok(())
        })
        .unwrap();
        assert!(
            matches!(
                b.admit_trial_at(&doc, || DECISION),
                Err(BrokerError::Storage(_))
            ),
            "{table}"
        );
        assert_eq!(counts(b), (0, 0, 0, 0));
        let q = doc.inquire(&key(2), id(90), DECISION + 1).unwrap();
        let reply = b.lookup_trial_at(&q, || DECISION + 2).unwrap();
        assert!(reply.answers(&doc, &q, DECISION + 3) && reply.body.receipt.is_none());
        b.transact(|db| Ok(db.execute_batch("DROP TRIGGER skip")?))
            .unwrap();
        let approved = b.admit_trial_at(&doc, || DECISION + 4).unwrap();
        assert!(approved.matches(&doc) && approved.body.admitted);
        assert_eq!(counts(b), (1, 1, 1, 2));
    }
}

#[test]
fn damaged_evidence_does_not_consume_the_admission() {
    for (table, column) in [
        ("managed_permissions", "consent"),
        ("managed_bindings", "evidence"),
    ] {
        let l = Lab::new();
        let (plan, _) = queue::prepare(&l, 1, 4);
        let doc = intent(&l, &plan, 71);
        let b = &l.broker;
        let change = |bytes: &[u8]| {
            b.transact(|db| {
                assert_eq!(
                    db.execute(&format!("UPDATE {table} SET {column}=?1"), [bytes])?,
                    1
                );
                Ok(())
            })
            .unwrap()
        };
        let original: Vec<u8> = b
            .transact(|db| {
                Ok(
                    db.query_row(&format!("SELECT {column} FROM {table}"), [], |row| {
                        row.get(0)
                    })?,
                )
            })
            .unwrap();
        let mut record: serde_json::Value = serde_json::from_slice(&original).unwrap();
        let signed = if column == "consent" {
            "offer"
        } else {
            "approval"
        };
        let sig = &mut record[signed]["signature"];
        assert!(sig.is_string());
        *sig = serde_json::Value::String("00".repeat(64));
        for bytes in [vec![1], serde_json::to_vec(&record).unwrap()] {
            change(&bytes);
            assert!(matches!(
                b.admit_trial_at(&doc, || DECISION),
                Err(BrokerError::Storage(_))
            ));
            assert_eq!(counts(b), (0, 0, 0, 0));
        }
        change(&original);
        let r = b.admit_trial_at(&doc, || DECISION + 1).unwrap();
        assert!(r.matches(&doc) && r.body.admitted);
    }
}

#[test]
fn a_damaged_latest_permission_is_not_a_withdrawal() {
    let l = Lab::new();
    let (plan, _) = queue::prepare(&l, 1, 4);
    let doc = intent(&l, &plan, 71);
    let b = &l.broker;
    let stamp = |ms| {
        b.transact(|db| {
            assert_eq!(
                db.execute("UPDATE managed_permissions SET recorded_ms=?1", [ms])?,
                1
            );
            Ok(())
        })
        .unwrap()
    };
    stamp(plan.offers[0].body.expires);
    assert!(matches!(
        b.admit_trial_at(&doc, || DECISION),
        Err(BrokerError::Storage(_))
    ));
    assert_eq!(counts(b), (0, 0, 0, 0));
    stamp(BASE + 100);
    let r = b.admit_trial_at(&doc, || DECISION + 1).unwrap();
    assert!(r.matches(&doc) && r.body.admitted);
}

#[test]
fn a_corrupted_previous_bid_is_not_a_final_admission_refusal() {
    let l = Lab::new();
    let (plan, p) = dispatch::pool(&l, 1, 4);
    let doc = intent(&l, &plan, 71);
    let pin = &p[0].host;
    let previous = dispatch::request(&p[0], 1, 1);
    let b = &l.broker;
    b.transact(|db|{
        let hold=&previous.hold.body;
        db.execute("INSERT INTO managed_fences(pool,epoch,reservation) VALUES(?1,?2,?3)",
            params![pin.pool,hold.epoch,hold.reservation])?;
        db.execute("INSERT INTO scoped_bids(reference,writer,route,execution,pool,offer,reservation,poll,binding,provision,bid,issued_ms)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,x'01',x'01',x'01',?9)",
            params![hash(9),pin.owner.member,hash(8),pin.device.execution,pin.pool,hash(7),
            previous.hold.body.reservation,previous.poll.body.id,BASE+120])?;
        Ok(())
    }).unwrap();
    assert!(matches!(
        b.admit_trial_at(&doc, || DECISION),
        Err(BrokerError::Storage(_))
    ));
    assert_eq!(counts(b), (0, 0, 0, 0));
    let q = doc.inquire(&key(2), id(90), DECISION + 1).unwrap();
    assert!(
        b.lookup_trial_at(&q, || DECISION + 2)
            .unwrap()
            .body
            .receipt
            .is_none()
    );
}
