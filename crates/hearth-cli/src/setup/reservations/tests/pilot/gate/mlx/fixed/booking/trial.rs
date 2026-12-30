use super::*;
mod evidence;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Cancel,
    Silence,
    Expire,
    Outer,
    Withdraw,
    Finish,
}

async fn busy(rig: &Rig, unit: &Unit) -> Option<i64> {
    let poll = async {
        loop {
            match rig.engine.observed_gpu_use(unit).await {
                Ok(true) => return Some(now()),
                Ok(false) => tokio::time::sleep(Duration::from_millis(150)).await,
                Err(_) => return None,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(25), poll)
        .await
        .ok()
        .flatten()
}

async fn run(lab: &mut Pilot, rig: &mut Rig, change: Change, seq: u8, external: bool) {
    let archive =
        (external && matches!(change, Change::Withdraw | Change::Finish)).then(evidence::directory);
    let broker = &lab.home;
    let node = &mut lab.nodes[0];
    let span = if change == Change::Expire {
        28_000
    } else {
        120_000
    };
    let ticket = node.proposal(seq, span);
    let slot = rig.scheduler.as_mut().unwrap();
    assert!(slot.outer.is_none());
    if external {
        slot.outer = Some(observer::connect(ticket));
    }
    let slot = rig.scheduler.as_ref().unwrap();
    let mut wrong = ticket;
    wrong.holder.owner = [47; 32];
    assert!(!slot.grant(wrong));
    let mut rival = Book::open(slot).unwrap();
    assert!(rival.reserve(ticket.holder, ticket, BUDGET, slot).is_err());
    assert!(slot.grant(ticket));
    assert!(!slot.cancel(wrong));
    let other = node.proposal(seq + 1, 120_000);
    let separate = slot.clone();
    let mut competing = slot.clone();
    competing.holder.owner = [91; 32];
    let rival_request = Reservation {
        holder: competing.holder,
        ..other
    };
    assert!(!competing.cancel(ticket));
    assert!(!competing.grant(rival_request));
    assert!(!separate.grant(other));
    let reference = lab.plan.offers[0].body.reference();
    let (mut book, held, r) = node.take(reference, seq, ticket, slot);
    assert!(rival.reserve(ticket.holder, ticket, BUDGET, slot).is_err());
    let d = broker.poll_managed(&r).unwrap();
    node.confirm(&lab.plan, &r, &d);
    let a = d.award.as_ref().unwrap();
    assert_eq!((a.task.shard, a.grant.body.attempt), (0, u32::from(seq)));
    let run = OwnerRun {
        plan: &lab.plan,
        policy: &node.consent,
        request: &r,
        reply: &d,
    };
    let source = Assignment {
        home: broker,
        plan: &lab.plan,
        request: &r,
        reply: &d,
    };
    let mut log = Journal::new(node, a);
    let active = arm(rig, node, &mut book, held, source, false).await;
    let admitted = active.admitted;
    if admitted {
        log.start(broker);
        if external {
            eprintln!("hearth-trial-admitted");
        }
    }
    let began = now();
    let mode = if change == Change::Finish {
        Mode::Complete
    } else {
        Mode::Monitored
    };
    let unit = active.unit.clone();
    let switch = async {
        tokio::time::sleep(Duration::from_millis(2200)).await;
        let activity = busy(rig, &unit).await;
        if change == Change::Finish || change == Change::Expire {
            return (activity, None, true);
        }
        let at = now();
        let confirmed = if change == Change::Cancel {
            process::revoke(&separate, ticket);
            !separate.cancel(ticket) && separate.live(ticket.ticket).is_none()
        } else if matches!(change, Change::Outer | Change::Withdraw) {
            if !separate.outer.as_ref().is_some_and(|o| o.covers(ticket)) {
                return (activity, None, false);
            }
            if change == Change::Outer {
                eprintln!("hearth-stop-observing");
            } else if let Some(observed) = activity {
                eprintln!("hearth-activity {observed}");
            } else {
                separate.silent.store(true, Ordering::Release);
            }
            true
        } else {
            separate.silent.store(true, Ordering::Release);
            true
        };
        let held = !separate.grant(other) && rival.outstanding() == Ok(Some(ticket));
        (activity, Some(at), confirmed && held)
    };
    let (collected, (activity, interruption, confirmed)) =
        tokio::join!(collect(rig, run, book, log, active, mode), switch);
    let mut book = Book::open(slot).unwrap();
    assert!(book.outstanding().unwrap().is_none());
    let (handback, expected) = match collected.result {
        Return::Lost(loss) => {
            assert!(loss.handback.body.result.is_empty());
            assert!(
                broker
                    .reconcile_own(&loss.handback, Some(&loss.surrender))
                    .unwrap()
            );
            (loss.handback, loss.expected && change != Change::Finish)
        }
        Return::Delivered(pending) => {
            let ack = broker
                .accept_writing(&pending.proof, &pending.output)
                .await
                .unwrap();
            assert!(book.acknowledge(&pending, &ack).unwrap());
            (pending.proof.handback, change == Change::Finish)
        }
    };
    assert!(!separate.grant(other));
    assert!(!competing.grant(rival_request));
    let blocked = slot.with(|s| s.outstanding()).unwrap().unwrap();
    assert!(blocked.claimed && blocked.exit_recorded && blocked.return_recorded);
    assert_eq!(blocked.cancelled, change == Change::Cancel);
    let receipt = book.verified_return(&r, &d, &handback, now()).unwrap();
    let checked = now();
    assert!(!separate.acknowledge(wrong, receipt));
    let mut changed = receipt;
    changed.exit.proof = [43; 32];
    assert!(!separate.acknowledge(ticket, changed));
    assert!(!separate.grant(other));
    assert!(collected.claim.clear(&mut book).is_err());
    assert!(slot.acknowledge(ticket, receipt));
    assert!(slot.with(|s| s.outstanding()).unwrap().is_none());
    collected.claim.clear(&mut book).unwrap();
    drop(collected.claim);
    let end = now();
    if let Some(dir) = archive
        && let Some(activity) = activity
    {
        evidence::Record {
            watch: slot.outer.as_ref().unwrap(),
            terminal: &collected.terminal,
            unit: &unit,
            handback: &handback,
            receipt,
            activity,
            withdrawal: collected.refusal,
            observed: collected.exit_observed,
            checked,
            returned: end,
        }
        .retain(&dir);
    }
    assert!(!separate.cancel(ticket));
    assert!(!separate.grant(ticket));
    assert!(slot.live(ticket.ticket).is_none());
    assert!(book.awaiting_ack().unwrap().is_empty());
    let seen = collected.first_exit_ms;
    let handback_at = handback.body.observed;
    eprintln!(
        "trial {change:?} epoch {} began {began} gpu {activity:?} changed {interruption:?} exit {seen} handback {handback_at} returned {end} expires {} remaining {}",
        ticket.epoch,
        ticket.ends_ms,
        ticket.ends_ms - end
    );
    assert!(
        confirmed,
        "trial observation ended before the scheduled change"
    );
    assert!(
        admitted && expected && end < ticket.ends_ms && seen <= handback_at && handback_at <= end
    );
    let active_at = activity.expect("no corroborated GPU activity during the trial");
    assert!((began..seen).contains(&active_at));
    if let Some(at) = interruption {
        assert!((active_at..active_at + 500).contains(&at));
        assert!(at >= began + 2100 && (at..at + 7000).contains(&seen));
        if change == Change::Silence {
            assert!(seen - at >= 650);
        }
    }
    if matches!(change, Change::Outer | Change::Withdraw) {
        let watch = slot.outer.as_ref().unwrap();
        assert!(!watch.current());
        assert_eq!(watch.observed_inactive(), change == Change::Withdraw);
        assert_eq!(collected.refusal.is_some(), change == Change::Withdraw);
        if let Some((reply, decision)) = collected.refusal {
            assert!(active_at <= reply && reply <= decision);
            eprintln!("hearth-refusal accepted {reply} stopped {decision}");
        }
        assert!(!separate.silent.load(Ordering::Acquire));
    }
    if change == Change::Finish && external {
        assert!(slot.outer.as_ref().unwrap().covers(ticket));
        assert!(!competing.grant(rival_request));
    }
    if change == Change::Finish && !external {
        assert!(competing.grant(rival_request));
        assert!(!slot.cancel(rival_request));
        assert!(slot.acknowledge(ticket, receipt));
        assert!(competing.live(rival_request.ticket).is_some());
        assert!(competing.cancel(rival_request));
    }
    if change == Change::Expire {
        assert!(seen >= ticket.ends_ms - BUDGET.get() as i64 - 50);
    }
}

#[tokio::test]
#[ignore = "requires a dedicated NVIDIA test slot, preinstalled model and local Docker socket"]
async fn a_durable_trial_booking_is_returned_only_after_its_bound_container_exits() {
    for change in [Change::Expire, Change::Silence, Change::Cancel] {
        let mut lab = Rig::pilot().await;
        let mut rig = Rig::open(&lab.home.config().data_dir);
        rig.scheduler = Some(Slot::provision(&lab.nodes[0], rig.boot.clone()));
        run(&mut lab, &mut rig, change, 1, false).await;
        if change == Change::Cancel {
            run(&mut lab, &mut rig, Change::Finish, 2, false).await;
        }
    }
}

#[tokio::test]
#[ignore = "requires a dedicated GPU and a private read-only allocation observer"]
async fn a_checked_outer_allocation_can_only_veto_a_single_gpu_trial() {
    let change = match std::env::var("HEARTH_TEST_ALLOCATION_CASE").as_deref() {
        Ok("silence") => Change::Outer,
        Ok("withdraw") => Change::Withdraw,
        Ok("complete") => Change::Finish,
        Ok("expiry") => Change::Expire,
        _ => panic!("choose silence, withdraw, complete or expiry"),
    };
    let mut lab = Rig::pilot().await;
    let mut rig = Rig::open(&lab.home.config().data_dir);
    rig.scheduler = Some(Slot::provision(&lab.nodes[0], rig.boot.clone()));
    run(&mut lab, &mut rig, change, 1, true).await;
}
