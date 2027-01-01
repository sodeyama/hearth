use super::*;

#[derive(Clone, Copy, Debug)]
enum FaultAt {
    ChangedGrant,
    ChangedEpoch,
    Disconnect,
    Stalled,
}

async fn trial(mode: FaultAt, cycle: u8) {
    let mut lab = Pilot::with_manifest(1, false, fixture).await;
    let runner = local_runner(&lab);
    let home = &lab.home;
    let plan = &lab.plan;
    let node = &mut lab.nodes[0];
    let (mut book, held, request, reply) = node.poll(home, plan, 1);
    let reservation = *held.reservation();
    let award = reply.award.as_ref().unwrap();
    let source = Assignment {
        home,
        plan,
        request: &request,
        reply: &reply,
    };
    let mut log = Journal::new(node, award);
    let (running, monitor) =
        begin(node, &mut book, held, source, &runner, NonZeroU64::new(450)).await;
    let Running {
        driver,
        control,
        clock,
        unit,
    } = running;
    let monitor = monitor.unwrap();
    log.start(home);
    let mut rival = Book::open(&node.local).unwrap();
    let write = book
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(
        rival
            .reserve(reservation.holder, reservation, BUDGET, &node.local)
            .is_err()
    );
    let busy = cycle == 1 && matches!(mode, FaultAt::ChangedGrant);
    if busy {
        let start = Instant::now();
        std::thread::sleep(Duration::from_millis(550));
        eprintln!("owner ledger held before loss for {:?}", start.elapsed());
    }
    let (checks, mut feed, changes) = monitor.finish();
    if busy {
        assert!(checks > 0);
    }
    let lose = async move {
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(80)).await;
            feed.refresh().unwrap();
        }
        let at = Instant::now();
        let late = match mode {
            FaultAt::Stalled => {
                let (resume, blocked) = mpsc::channel();
                changes.send(Change::Stall(blocked)).unwrap();
                let thread = tokio::task::spawn_blocking(move || feed.refresh().is_ok());
                Some((resume, thread))
            }
            FaultAt::Disconnect => {
                drop(feed);
                None
            }
            cause => {
                match cause {
                    FaultAt::ChangedGrant => changes.send(Change::Grant).unwrap(),
                    FaultAt::ChangedEpoch => changes.send(Change::Epoch).unwrap(),
                    _ => unreachable!(),
                }
                assert!(feed.refresh().is_err());
                None
            }
        };
        (at, late)
    };
    let (run, (at, late)) = tokio::join!(driver.finish(), lose);
    let elapsed = at.elapsed();
    assert!(!control.interrupt());
    assert!(!clock.lost.load(Ordering::Acquire));
    assert_eq!(run.outcome, Outcome::Interrupted);
    assert!(run.result.is_err());
    assert!(elapsed < Duration::from_secs(3));
    if let Some((resume, thread)) = late {
        assert!(!thread.is_finished());
        resume.send(()).unwrap();
        assert!(!thread.await.unwrap());
        assert!(elapsed >= Duration::from_millis(400));
    }
    write.commit().unwrap();
    assert!(book.awaiting_ack().unwrap().is_empty());
    let mut next = reservation;
    next.ticket = [122; 16];
    next.epoch += 1;
    let mut authority = node.local.clone();
    authority.observed = Some(next);
    assert!(
        rival
            .reserve(next.holder, next, BUDGET, &authority)
            .is_err()
    );
    assert_eq!(rival.outstanding().unwrap(), Some(reservation));
    drop(book);
    let mut book = Book::open(&node.local).unwrap();
    let h = log.release(&mut book, unit, run.outcome, "");
    let surrender = Surrender {
        grant: log.grant,
        handback: h.body.reference(),
        issued: now(),
    }
    .sign(&key(node.n + 10))
    .unwrap();
    book.verified_return(&request, &reply, &h, now()).unwrap();
    assert!(home.reconcile_own(&h, Some(&surrender)).unwrap());
    assert!(!home.reconcile_own(&h, Some(&surrender)).unwrap());
    assert_eq!(phase(home, plan, award.task.shard), Phase::Retry);
    let fresh = rival
        .reserve(next.holder, next, BUDGET, &authority)
        .unwrap();
    assert_eq!(fresh.reservation(), &next);
    node.local = authority;
    let exit = Exit {
        target: rival.target(&next).unwrap(),
        ending: Ending::NeverStarted,
        proof: [124; 32],
    };
    let mut host = custodian(node, exit);
    rival.record_exit(&next, &host).unwrap();
    rival.hand_back(&next, &mut host).unwrap();
    assert!(rival.outstanding().unwrap().is_none());
    eprintln!(
        "observed reservation loss trial={cycle} cause={mode:?} reaped={elapsed:?} accepted=0 reacquired=1"
    );
}

#[tokio::test]
#[ignore = "requires the fixed local MLX driver and an isolated owner database"]
async fn monitored_mlx_reaps_one_unit_while_the_source_or_store_is_stalled() {
    for cycle in 1..=3 {
        for fault in [
            FaultAt::ChangedGrant,
            FaultAt::ChangedEpoch,
            FaultAt::Disconnect,
            FaultAt::Stalled,
        ] {
            trial(fault, cycle).await;
        }
    }
}
