use super::*;
use super::{
    dispatch::{pool, request},
    receipt::valid,
    retire::interrupted,
};
use hearth_client::managed::{Ending, view::*};

fn status(lab: &Lab, job: &str, from: u32, now: i64) -> Page {
    let b = &lab.broker;
    let q = Inspect::Status {
        job: job.into(),
        from,
    };
    let snapshot = b
        .transact(|db| b.observe_managed(db, &lab.owner, &q, now))
        .unwrap();
    assert!(snapshot.answers(&lab.owner, &q));
    let Readout::Status { page } = snapshot.data else {
        panic!()
    };
    page
}

#[tokio::test]
async fn a_signed_observation_does_not_repeat_unverified_start_columns() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 1, 16);
    let job = &plan.order.body.job;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, _) = valid(&plan, &p[0], &r, &d);
    b.start_at(&proof.start(), || BASE + 240).unwrap();
    let query = Inspect::Status {
        job: job.clone(),
        from: 0,
    };
    let read = || b.transact(|db| b.observe_managed(db, &lab.owner, &query, BASE + 300));
    let clean = read().unwrap();
    let change = |diff: i64, prefix: &hearth_client::managed::StartReport| {
        b.transact(|db| {
            db.execute(
                "UPDATE managed_starts SET started_ms=started_ms+?1,events=?2",
                params![diff, serde_json::to_vec(prefix).unwrap()],
            )?;
            Ok(())
        })
        .unwrap()
    };
    change(1, &proof.start());
    assert!(read().is_err());
    let mut other = proof.start();
    other.started = other.started.body.sign(&key(8)).unwrap();
    change(-1, &other);
    assert!(read().is_err());
    change(0, &proof.start());
    assert_eq!(clean, read().unwrap());
}

#[tokio::test]
async fn the_owner_sees_assignment_start_stop_retry_and_audit_wait_as_separate_states() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 2, 16);
    let job = &plan.order.body.job;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let first = |ms| status(&lab, job, 0, BASE + ms).rows[0].clone();
    assert_eq!(first(161).phase, Phase::Waiting);
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, _) = valid(&plan, &p[0], &r, &d);
    let a = first(201);
    assert_eq!(a.phase, Phase::Assigned);
    let info = a.last.unwrap();
    assert_eq!(info.device, p[0].host.device.target);
    assert_eq!(info.attempt, 1);
    assert!(info.start.is_none());
    b.start_at(&proof.start(), || BASE + 220).unwrap();
    assert_eq!(first(221).phase, Phase::StartReported);
    assert_eq!(first(60_200).phase, Phase::AwaitingReturn);
    b.withdraw_permission_at(&p[0].host, &r.poll.body.offer, || BASE + 223)
        .unwrap();
    let stopping = first(225);
    assert_eq!(stopping.phase, Phase::AwaitingReturn);
    assert!(stopping.last.unwrap().stop_requested);
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    b.reconcile_at(&h, Some(&s), || BASE + 240).unwrap();
    assert_eq!(first(241).phase, Phase::Retry);
    let r2 = request(&p[1], 2, 1);
    let d2 = b.poll_at(&r2, || BASE + 300).unwrap();
    let a2 = first(310);
    assert_eq!(a2.phase, Phase::Assigned);
    let second = a2.last.unwrap();
    assert_eq!(second.attempt, 2);
    assert_eq!(second.device, p[1].host.device.target);
    assert!(second.start.is_none());
    let (proof, out) = valid(&plan, &p[1], &r2, &d2);
    b.accept_at(&proof, &out, || BASE + 360).await.unwrap();
    let page = status(&lab, job, 0, BASE + 400);
    assert_eq!(
        page.counts,
        Totals {
            total: 4,
            open: 3,
            pending_audit: 1,
            ..Totals::default()
        }
    );
    assert_eq!(page.rows[0].phase, Phase::PendingAudit);
    let info = page.rows[0].last.as_ref().unwrap();
    assert_eq!(info.start.unwrap().started_ms, BASE + 310);
    assert_eq!(info.returned.unwrap().recorded_ms, BASE + 360);
    let raw = serde_json::to_string(&page).unwrap();
    for omitted in [
        &plan.salt,
        &p[1].host.device.execution,
        &p[1].host.pool,
        &plan.order.signature,
        &lab.owner.key,
    ] {
        assert!(!raw.contains(omitted));
    }
}

#[test]
fn authorize_before_inventory_counts_and_page_selection() {
    let lab = Lab::new();
    let (plan, p) = pool(&lab, 2, 260);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let other = Identity::new("github:bob", "home.example", key(88).public_key());
    let account = Account {
        member: other.canonical_id(),
        key: other.public_key.clone(),
        guild: lab.owner.guild.clone(),
    };
    b.add_member(other, instant(BASE)).unwrap();
    let at = BASE + 180;
    let read = |owner: &Account, q: &Inspect| b.transact(|db| b.observe_managed(db, owner, q, at));
    let mine = read(&lab.owner, &Inspect::Inventory).unwrap();
    assert_eq!(
        mine.data,
        Readout::Inventory {
            devices: p.iter().map(|s| s.host.device.clone()).collect()
        }
    );
    let empty = Readout::Inventory { devices: vec![] };
    assert_eq!(read(&account, &Inspect::Inventory).unwrap().data, empty);
    let job = &plan.order.body.job;
    for from in [0, 64, 65, u32::MAX] {
        let q = Inspect::Status {
            job: job.clone(),
            from,
        };
        assert!(read(&account, &q).is_err());
        assert_eq!(read(&lab.owner, &q).is_ok(), from < 65);
    }
    assert_eq!(status(&lab, job, 0, at).next(), Some(64));
    let tail = status(&lab, job, 64, at);
    assert_eq!(tail.rows.len(), 1);
    assert_eq!(tail.next(), None);
    b.transact(|db| {
        store::devices::revoke(db, &lab.owner.member, &p[0].host.device.target, at / 1000)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        read(&lab.owner, &Inspect::Inventory).unwrap().data,
        Readout::Inventory {
            devices: vec![p[1].host.device.clone()]
        }
    );
}

#[tokio::test]
async fn even_a_resigned_prefix_must_match_its_finished_delivery_on_read_and_replay() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 1, 16);
    let job = &plan.order.body.job;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, out) = valid(&plan, &p[0], &r, &d);
    let start = proof.start();
    assert!(b.start_at(&start, || BASE + 220).unwrap());
    b.accept_at(&proof, &out, || BASE + 300).await.unwrap();
    let query = Inspect::Status {
        job: job.clone(),
        from: 0,
    };
    let read = || b.transact(|db| b.observe_managed(db, &lab.owner, &query, BASE + 400));
    let pristine = read().unwrap();
    let replace = |value: &hearth_client::managed::StartReport| {
        b.transact(|db| {
            db.execute(
                "UPDATE managed_starts SET started_ms=?1,events=?2",
                params![
                    value.started.body.observed,
                    serde_json::to_vec(value).unwrap()
                ],
            )?;
            Ok(())
        })
        .unwrap()
    };
    let mut other = start.clone();
    other.started.body.observed += 1;
    other.started = other.started.body.sign(&key(4)).unwrap();
    replace(&other);
    assert!(read().is_err());
    assert!(b.start_at(&other, || BASE + 410).is_err());
    replace(&start);
    assert_eq!(read().unwrap(), pristine);
    assert!(!b.start_at(&start, || BASE + 410).unwrap());
    b.transact(|db| {
        db.execute("UPDATE managed_receipts SET accepted_ms=accepted_ms+1", [])?;
        Ok(())
    })
    .unwrap();
    assert!(read().is_err());
}

#[tokio::test]
async fn older_receipts_recover_the_verified_start_at_the_original_acceptance_time() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 1, 16);
    let job = &plan.order.body.job;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, out) = valid(&plan, &p[0], &r, &d);
    let ack = b.accept_at(&proof, &out, || BASE + 300).await.unwrap();
    let expected = status(&lab, job, 0, BASE + 400);
    b.transact(|db| {
        db.execute_batch(
            "DROP TRIGGER managed_require_window;
             DROP TABLE managed_audit_windows;
             ALTER TABLE controller_audience DROP COLUMN owner_attempt_limit;
             DROP TABLE trial_polls;
             DROP TABLE trial_admissions;
             DROP TABLE scoped_waits;
             DROP INDEX managed_attempt_by_execution;
             DROP TABLE managed_stop_proofs;
             DROP TABLE managed_stop_sets;
             DROP TABLE scoped_observations;
             DROP TABLE scoped_reports;
             DROP TABLE scoped_escrows;
             DROP TABLE scoped_downloads;
             DROP TABLE scoped_journal;
             DROP TABLE scoped_opinions;
             DROP TABLE scoped_questions;
             DROP TABLE scoped_samples;
             DROP TABLE scoped_witnesses;
             DROP TABLE scoped_commitments;
             DROP TABLE scoped_preparations;
             DROP TABLE scoped_choices;
             DROP TABLE scoped_bids;
             DROP TABLE scoped_refusals;
             DROP TABLE scoped_clock;
             DROP TABLE scoped_writers;
             DROP TABLE scoped_jobs;
             DROP TABLE capacity_queries;
             DROP TABLE capacity_polls;
             DROP TABLE capacity_heads;
             DROP TABLE capacity_challenges;
             DROP TABLE managed_starts;
             PRAGMA user_version=33;",
        )?;
        Ok(())
    })
    .unwrap();
    let home = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    home.serving_audience().unwrap();
    let query = Inspect::Status {
        job: job.clone(),
        from: 0,
    };
    let read = || home.transact(|db| home.observe_managed(db, &lab.owner, &query, BASE + 400));
    let page = || match read().unwrap().data {
        Readout::Status { page } => page,
        _ => panic!(),
    };
    assert_eq!(page(), expected);
    assert!(!home.start_at(&proof.start(), || BASE + 350).unwrap());
    assert_eq!(
        home.accept_at(&proof, &out, || BASE + 400).await.unwrap(),
        ack
    );
    assert_eq!(page(), expected);
    let change = |value: &hearth_client::managed::WritingProof| {
        home.transact(|db| {
            db.execute(
                "UPDATE managed_receipts SET proof=?1",
                [serde_json::to_vec(value).unwrap()],
            )?;
            Ok(())
        })
        .unwrap()
    };
    let mut bad = proof.clone();
    bad.events[1].body.observed += 1;
    bad.events[1] = bad.events[1].body.clone().sign(&key(4)).unwrap();
    change(&bad);
    assert!(read().is_err());
    change(&proof);
    assert_eq!(page(), expected);
    home.transact(|db| {
        db.execute("UPDATE managed_receipts SET accepted_ms=accepted_ms+1", [])?;
        Ok(())
    })
    .unwrap();
    assert!(read().is_err());
}

#[tokio::test]
#[ignore = "manual private page timing with confirmed deliveries"]
async fn measure_owner_history_in_a_full_page_with_ten_thousand_shards() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 1, 40_000);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let job = &plan.order.body.job;
    for seq in 1..=64 {
        let r = request(&p[0], 1, seq);
        let t = BASE + 200 + i64::from(seq) * 100;
        let d = b.poll_at(&r, || t).unwrap();
        let (proof, out) = valid(&plan, &p[0], &r, &d);
        b.start_at(&proof.start(), || t + 20).unwrap();
        b.accept_at(&proof, &out, || t + 50).await.unwrap();
    }
    let start = std::time::Instant::now();
    let p = status(&lab, job, 0, BASE + 7000);
    eprintln!("64 accepted starts in 10000 shards: {:?}", start.elapsed());
    assert_eq!((p.counts.open, p.counts.pending_audit), (9936, 64));
    assert_eq!((p.next(), p.rows.len()), (Some(64), 64));
    for row in &p.rows {
        assert_eq!(row.phase, Phase::PendingAudit);
        let last = row.last.as_ref().unwrap();
        assert_eq!(
            last.returned.unwrap().recorded_ms - last.start.unwrap().recorded_ms,
            30
        );
    }
}

#[test]
#[ignore = "manual private page timing"]
fn measure_owner_pages_with_ten_thousand_shards() {
    let lab = Lab::new();
    let (plan, _) = pool(&lab, 2, 40_000);
    lab.broker.enqueue_at(&plan, || BASE + 160).unwrap();
    let job = &plan.order.body.job;
    let start = std::time::Instant::now();
    for from in [0, 5_000, 9_999] {
        let p = status(&lab, job, from, BASE + 200);
        assert_eq!(p.counts.open, 10_000);
        assert_eq!(p.rows.len(), if from == 9999 { 1 } else { 64 });
    }
    eprintln!("three bounded pages of 10000 shards: {:?}", start.elapsed());
}
