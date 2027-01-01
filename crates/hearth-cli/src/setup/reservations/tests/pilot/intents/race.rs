use super::*;
use crate::setup::reservations::intents::State;
use std::{sync::Barrier, thread};

#[tokio::test]
async fn competing_clients_and_recovery_observe_only_one_booking_or_one_abort() {
    let lab = Lab::admitted(1).await;
    let w = lab.host(0);
    let holder = w.holder();
    let mut left = w.open();
    let mut right = w.open();
    let mut proposal = w.source.clone();
    proposal.reservation.ticket = [90; 16];
    proposal.reservation.epoch += 1;
    let barrier = Barrier::new(2);
    let (a, b) = thread::scope(|scope| {
        let task = scope.spawn(|| {
            barrier.wait();
            left.propose_trial(holder, w.source.clone(), &w.check())
        });
        barrier.wait();
        let other = right.propose_trial(holder, proposal, &w.check());
        (task.join().unwrap(), other)
    });
    assert_ne!(a.is_ok(), b.is_ok());
    let first = a.or(b).unwrap();
    let (granted, aborted) = thread::scope(|scope| {
        let task = scope.spawn(|| {
            let mut s = left.schedule(holder).unwrap();
            barrier.wait();
            s.grant_intent(&first, &w.check())
        });
        let mut other = right.schedule(holder).unwrap();
        barrier.wait();
        let answer = other.abort_intent(&first);
        (task.join().unwrap(), answer)
    });
    assert_ne!(granted.is_ok(), aborted.is_ok());
    drop(left);
    drop(right);
    let mut b = w.open();
    let mut s = b.schedule(holder).unwrap();
    if granted.is_ok() {
        assert_eq!(s.observe_intent(&first).unwrap(), State::Booked);
        assert_eq!(
            s.outstanding().unwrap().unwrap().target.reservation,
            first.proposal().reservation
        );
        s.close_unused(&first).unwrap();
        assert_eq!(s.observe_intent(&first).unwrap(), State::Closed);
    } else {
        assert_eq!(s.observe_intent(&first).unwrap(), State::Denied);
    }
    assert!(s.outstanding().unwrap().is_none());
    assert!(s.grant_intent(&first, &w.check()).is_err());
    assert!(b.pending_intent(holder).unwrap().is_none());
}

#[tokio::test]
async fn a_grant_cannot_race_a_claim_into_an_unconfirmed_return() {
    let lab = Lab::admitted(1).await;
    let mut w = lab.host(0);
    let h = w.holder();
    let item = w.propose();
    w.local.observed = Some(w.source.reservation);
    let mut left = w.open();
    let mut right = w.open();
    left.schedule(h)
        .unwrap()
        .grant_intent(&item, &w.check())
        .unwrap();
    let gate = Barrier::new(2);
    let (claimed, cancelled) = thread::scope(|scope| {
        let task = scope.spawn(|| {
            gate.wait();
            left.claim_intent(h, &item, &w.local, &w.check())
        });
        let mut s = right.schedule(h).unwrap();
        gate.wait();
        let result = s.close_unused(&item);
        (task.join().unwrap(), result)
    });
    assert_ne!(claimed.is_ok(), cancelled.is_ok());
    let mut b = w.open();
    let status = b.schedule(h).unwrap().observe_intent(&item).unwrap();
    match claimed {
        Ok(held) => {
            assert_eq!(status, State::Claimed);
            assert_eq!(b.outstanding().unwrap().as_ref(), Some(held.reservation()));
            assert!(b.schedule(h).unwrap().close_unused(&item).is_err());
        }
        Err(_) => {
            assert_eq!(status, State::Closed);
            assert!(b.outstanding().unwrap().is_none());
        }
    }
    assert!(b.claim_intent(h, &item, &w.local, &w.check()).is_err());
}

#[tokio::test]
async fn a_local_stop_and_a_dispatch_share_one_order_even_across_a_restart() {
    let lab = Lab::admitted(1).await;
    let mut w = lab.host(0);
    let h = w.holder();
    let mut left = w.open();
    let mut right = w.open();
    let claimed = w.claim(&mut left);
    let item = claimed.intent();
    let r = claimed.reservation();
    let t = left.target(r).unwrap();
    let gate = Barrier::new(2);
    let (stop, sent) = thread::scope(|scope| {
        let send = scope.spawn(|| {
            let check = WorkerCheck {
                active: Some(&t),
                ..w.check()
            };
            gate.wait();
            left.prepare_trial_poll(&claimed, w.request(), &key(11), &check, &w.local)
        });
        let mut s = right.schedule(h).unwrap();
        gate.wait();
        (s.cancel(*r), send.join().unwrap())
    });
    drop(left);
    drop(right);
    let mut b = w.open();
    let controller = &lab.pilot.home;
    if stop == Err(Fault::Unavailable) {
        assert!(sent.is_ok());
        let mut authority = b.schedule(h).unwrap();
        let pending = authority.outstanding().unwrap().unwrap();
        assert_eq!(pending.target, t);
        assert!(!pending.cancelled);
        authority.cancel(*r).unwrap();
    } else {
        stop.unwrap();
    }
    assert!(
        b.schedule(h)
            .unwrap()
            .outstanding()
            .unwrap()
            .unwrap()
            .cancelled
    );
    let check = WorkerCheck {
        active: Some(&t),
        ..w.check()
    };
    assert!(
        b.prepare_trial_poll(&claimed, w.request(), &key(11), &check, &w.local)
            .is_err()
    );
    let recovered = b.recover_dispatch(h, item, controller, &key(11));
    if sent.is_ok() {
        assert!(recovered.unwrap().is_none());
    } else {
        assert!(recovered.is_err());
    }
    assert_eq!(b.target(r).unwrap(), t);
    assert!(b.schedule(h).unwrap().close_unused(item).is_err());
}

#[tokio::test]
async fn a_failed_journal_write_cannot_leave_a_grant_on_the_hold() {
    let lab = Lab::admitted(1).await;
    let mut worker = lab.host(0);
    let holder = worker.holder();
    let mut book = worker.open();
    let claimed = worker.claim(&mut book);
    let item = claimed.intent();
    let r = claimed.reservation();
    let poll = worker.prepare(&mut book, &claimed);
    let home = &lab.pilot.home;
    let granted = home.dispatch_trial(&poll).unwrap();
    assert!(granted.decision.award.is_some());
    book.db
        .execute_batch(
            "CREATE TEMP TRIGGER skip BEFORE UPDATE OF decision ON trial_intents
       BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    assert!(book.remember_dispatch(holder, item, &granted).is_err());
    drop(book);
    let mut restored = worker.open();
    assert!(restored.target(r).unwrap().attempt.is_none());
    assert_eq!(
        restored
            .recover_dispatch(holder, item, home, &key(11))
            .unwrap(),
        Some(granted)
    );
    assert!(restored.target(r).unwrap().attempt.is_some());
}

#[tokio::test]
async fn a_busy_cancellation_cannot_prove_a_stop_or_release_the_hold() {
    let lab = Lab::admitted(1).await;
    let mut w = lab.host(0);
    let h = w.holder();
    let mut writer = w.open();
    let mut operator = w.open();
    let claimed = w.claim(&mut writer);
    let r = claimed.reservation();
    let mut authority = operator.schedule(h).unwrap();
    let tx = writer
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(authority.cancel(*r), Err(Fault::Unavailable));
    tx.commit().unwrap();
    drop(writer);
    drop(operator);
    let mut recovered = w.open();
    let before = recovered
        .schedule(h)
        .unwrap()
        .outstanding()
        .unwrap()
        .unwrap();
    assert_eq!(before.target.reservation, *r);
    assert!(!before.cancelled);
    assert!(
        recovered
            .schedule(h)
            .unwrap()
            .close_unused(claimed.intent())
            .is_err()
    );
    recovered.schedule(h).unwrap().cancel(*r).unwrap();
    drop(recovered);
    let mut latest = w.open();
    let after = latest.schedule(h).unwrap().outstanding().unwrap().unwrap();
    assert!(after.cancelled);
    assert_eq!(after.target, before.target);
    assert!(!after.return_recorded);
    assert!(!after.exit_recorded);
    assert!(latest.pending_intent(h).unwrap().is_some());
}
