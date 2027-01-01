use super::*;
use hearth_client::managed::{Outcome as Decision, Surrender};
use progress::Review;

#[tokio::test]
async fn two_local_devices_finish_four_slots_once_despite_a_stop_and_restart() {
    recover(Review::Internal).await;
}

#[tokio::test]
#[ignore = "requires the matching hearth binary and Python 3"]
async fn agent_observes_an_interrupted_queue_through_both_device_returns() {
    recover(Review::Reader).await;
}

#[tokio::test]
#[ignore = "requires the matching hearth binary and Python 3"]
async fn the_owner_and_agent_agree_after_an_audit_window_change_on_restart() {
    recover(Review::ShortenNextWindow).await;
}

async fn recover(review: Review) {
    let mut lab = Pilot::open(2).await;
    let plan = &lab.plan;
    let [first, second] = lab.nodes.as_mut_slice() else {
        unreachable!()
    };
    let (mut book_a, hold_a, r_a, d_a) = first.poll(&lab.home, plan, 1);
    let (mut book_b, hold_b, r_b, d_b) = second.poll(&lab.home, plan, 1);
    launch(&mut book_a, hold_a, first, &lab.home, plan, &r_a, &d_a);
    launch(&mut book_b, hold_b, second, &lab.home, plan, &r_b, &d_b);
    let run_a = OwnerRun {
        plan,
        policy: &first.consent,
        request: &r_a,
        reply: &d_a,
    };
    let (checked, raw) = output(&run_a);
    let proof = evidence(&mut book_a, first, &run_a, &checked);
    book_a.stage(&run_a, &proof, &raw, &checked, now()).unwrap();
    let ack = lab.home.accept_writing(&proof, &raw).await.unwrap();
    let first_slot = d_a.award.as_ref().unwrap().task.slot.clone();
    let stopped = d_b.award.as_ref().unwrap();
    assert_eq!(stopped.task.shard, 1);
    let reference = &r_b.poll.body.offer;
    lab.home
        .withdraw_permission(&second.consent.host, reference)
        .unwrap();
    assert!(
        lab.home
            .current_assignment(plan, &second.consent, &r_b, &d_b)
            .is_err()
    );
    let handback = returned(
        &mut book_b,
        second,
        &d_b,
        Outcome::Interrupted,
        String::new(),
        now(),
    );
    let surrender = Surrender {
        grant: handback.body.grant.clone(),
        handback: handback.body.reference(),
        issued: now(),
    }
    .sign(&key(12))
    .unwrap();
    let mut config = lab.home.config().clone();
    if review == Review::ShortenNextWindow {
        config.policy.audit_window_hours = 0;
    }
    drop(lab.home);
    drop((book_a, checked, raw, r_a, d_a));
    drop(book_b);
    let home = Arc::new(Broker::open(config).unwrap().with_device_control().unwrap());
    let mut book = Book::open(&first.local).unwrap();
    let pending = book
        .pending_writing(&proof.delivery.body.grant)
        .unwrap()
        .unwrap();
    let saved = home
        .accept_writing(&pending.proof, &pending.output)
        .await
        .unwrap();
    assert_eq!(saved, ack);
    assert!(book.acknowledge(&pending, &saved).unwrap());
    assert!(book.awaiting_ack().unwrap().is_empty());
    drop(book);
    assert!(home.reconcile_own(&handback, None).is_err());
    let book = Book::open(&second.local).unwrap();
    book.verified_return(&r_b, &d_b, &handback, now()).unwrap();
    assert!(home.reconcile_own(&handback, Some(&surrender)).unwrap());
    assert!(!home.reconcile_own(&handback, Some(&surrender)).unwrap());
    progress::observe(&home, plan, 2, review).await;
    assert_eq!(home.poll_managed(&r_b).unwrap(), d_b);
    assert!(
        home.current_assignment(plan, &second.consent, &r_b, &d_b)
            .is_err()
    );
    let mut slots = std::collections::BTreeSet::from([first_slot]);
    let mut attempts = vec![(0, 1)];
    for n in 2..=4 {
        report_ready(&home, first, u32::from(n)).await;
        let (mut book, hold, r, d) = first.poll(&home, plan, n);
        let award = d.award.as_ref().unwrap();
        let task = &award.task;
        if n == 2 {
            assert_eq!(task.slot, stopped.task.slot);
        }
        assert!(slots.insert(task.slot.clone()));
        attempts.push((task.shard, award.grant.body.attempt));
        launch(&mut book, hold, first, &home, plan, &r, &d);
        let run = OwnerRun {
            plan,
            policy: &first.consent,
            request: &r,
            reply: &d,
        };
        let (checked, out) = output(&run);
        let proof = evidence(&mut book, first, &run, &checked);
        assert!(book.stage(&run, &proof, &out, &checked, now()).unwrap());
        let pending = book
            .pending_writing(&proof.delivery.body.grant)
            .unwrap()
            .unwrap();
        let ack = home.accept_writing(&proof, &out).await.unwrap();
        assert!(book.acknowledge(&pending, &ack).unwrap());
        assert!(book.awaiting_ack().unwrap().is_empty());
        assert!(book.outstanding().unwrap().is_none());
        progress::observe(&home, plan, usize::from(n) + 1, review).await;
    }
    assert_eq!(slots.len(), 4);
    assert_eq!(attempts, [(0, 1), (1, 2), (2, 1), (3, 1)]);
    let db = Connection::open_with_flags(
        home.config().data_dir.join("guild.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let sql = "SELECT (SELECT count(*) FROM managed_receipts WHERE audit='waiting'),
        (SELECT count(*) FROM managed_slots WHERE state='accepted'),
        (SELECT count(*) FROM managed_attempts WHERE returned_ms IS NULL),
        (SELECT count(*) FROM managed_attempts WHERE state='surrendered'),
        (SELECT count(*) FROM members), (SELECT sum(ncu) FROM members)";
    let counts: (u32, u32, u32, u32, u32, f64) = db
        .query_row(sql, [], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .unwrap();
    assert_eq!(counts, (4, 4, 0, 1, 1, 0.0));
    progress::check_windows(&db, review);
    assert_eq!(d_b.answer.body.outcome, Decision::Granted);
}
