use super::*;

fn lower_then_restore_profile_limit(worker: &Worker) {
    let profile = &worker.profile;
    let offset = profile.get("worker.schedule")[0]["utc_offset_minutes"]
        .as_i64()
        .unwrap() as i16;
    let mut reduced = profile.clone();
    reduced
        .settings
        .insert("worker.daily_minutes".into(), json!(3));
    for (revision, next) in [(1, &reduced), (2, profile)] {
        worker
            .open()
            .approve_pool_profiles(&worker.local, revision, offset, &[next], worker.local.at)
            .unwrap();
    }
}

fn denied(worker: &Worker, span: i64) {
    let mut proposal = worker.source.clone();
    let r = &mut proposal.reservation;
    r.ends_ms = r.begins_ms + span;
    let holder = worker.holder();
    assert!(matches!(
        worker
            .open()
            .propose_trial(holder, proposal, &worker.check()),
        Err(Fault::Unavailable)
    ));
    let mut book = worker.open();
    assert!(book.pending_intent(holder).unwrap().is_none());
    assert!(book.outstanding().unwrap().is_none());
    assert!(
        book.schedule(holder)
            .unwrap()
            .outstanding()
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_retry_cannot_overspend_the_second_workers_daily_budget_after_restart() {
    let mut lab = Lab::gpu_pair().await;
    let left = Reserved::new(&lab, 0);
    let right = Reserved::new(&lab, 1);
    let a = left.answer(&lab);
    let b = right.answer(&lab);
    assert_eq!(a.decision.award.as_ref().unwrap().task.shard, 0);
    assert_eq!(b.decision.award.as_ref().unwrap().task.shard, 1);
    let first = left.release(&mut lab, &a);
    let second = right.release(&mut lab, &b);
    lab.restart();
    let before = lab.page();
    assert_eq!((before.counts.open, before.counts.held), (4, 0));
    let mut worker = Reserved::next_host(&lab, 1, second, 2);
    lower_then_restore_profile_limit(&worker);
    let usage = worker
        .open()
        .worker_time(&worker.profile, worker.local.at, None)
        .unwrap();
    assert_eq!(usage.charged_ms, 120_000);
    assert_eq!(usage.until_ms - worker.local.at.unix_ms, 60_000);
    let minimum = i64::try_from(worker.source.minimum_ms().unwrap().get()).unwrap();
    assert_eq!(minimum, 17_000);
    for span in [minimum - 1, minimum, 60_001, 120_000] {
        denied(&worker, span);
    }
    lab.restart();
    assert_eq!(lab.page(), before);
    assert_eq!(
        lab.distribution().offers[1].delay,
        Delay::AwaitingReservation
    );
    worker.source.reservation.ends_ms = usage.until_ms;
    let retry = Reserved::reserve(1, worker);
    let budget = retry.claim.intent().budget();
    assert_eq!((budget.limit_ms, budget.charged_ms), (180_000, 120_000));
    assert_eq!(budget.until_ms, usage.until_ms);
    let answer = retry.answer(&lab);
    let grant = &answer.decision.award.as_ref().unwrap().grant.body;
    assert_eq!((grant.shard, grant.attempt), (0, 2));
    assert_eq!(retry.answer(&lab), answer);
    let moved = lab.page();
    assert_eq!(moved.rows[1..], before.rows[1..]);
    let last = moved.rows[0].last.as_ref().unwrap();
    assert_eq!(last.device, lab.pilot.nodes[1].consent.host.device.target);
    assert!(last.start.is_none());
    let second = retry.release(&mut lab, &answer);
    lab.restart();
    let closed = lab.page();
    assert_eq!((closed.counts.open, closed.counts.held), (4, 0));
    let spent = Reserved::next_host(&lab, 1, second, 3);
    denied(&spent, 60_000);
    assert_eq!(lab.page(), closed);
    assert_eq!(
        lab.distribution().offers[1].delay,
        Delay::AwaitingReservation
    );
    let other = Reserved::resume(&lab, 0, first, 2);
    let final_reply = other.answer(&lab);
    let last = &final_reply.decision.award.as_ref().unwrap().grant.body;
    assert_eq!((last.shard, last.attempt), (0, 3));
    other.release(&mut lab, &final_reply);
    assert_eq!(lab.distribution().outstanding, 0);
    eprintln!("daily cap 180000 ms, prior 120000 ms, retry 60000 ms, next refused");
}
