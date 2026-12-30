use super::*;
use hearth_client::{
    device::{Response, Scope},
    managed::{Attestation, Cessation, Proof, Stage},
};

async fn stop_and_reap(loss: bool, cycle: u8) {
    let mut lab = Pilot::with_manifest(2, false, fixture).await;
    let runner = local_runner(&lab);
    let plan = &lab.plan;
    let home = &lab.home;
    let job = plan.verified().unwrap();
    let owner = job.requester();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(home.clone(), listener, async {
        let _ = done.await;
    }));
    let client = OwnerClient::new(
        &url,
        &owner.guild.key,
        Credentials::new("github:alice", "home.example", key(2)),
    )
    .unwrap();
    let node = &mut lab.nodes[0];
    let (mut book, held, request, reply) = node.poll(home, plan, 1);
    let run = OwnerRun {
        plan,
        policy: &node.consent,
        request: &request,
        reply: &reply,
    };
    let a = reply.award.as_ref().unwrap();
    let mut log = Journal::new(node, a);
    let source = Assignment {
        home,
        plan,
        request: &request,
        reply: &reply,
    };
    let Running {
        driver,
        control,
        clock,
        unit,
    } = launch(node, &mut book, held, source, &runner).await;
    log.start(home);
    let id = id(213);
    let host = &node.consent.host;
    let query = || home.managed_stop_counts(owner, &id).unwrap().1;
    let stop_and_lose = async {
        tokio::time::sleep(Duration::from_millis(350)).await;
        let msg = Command::Stop {
            request_id: id.clone(),
            scope: Scope::All,
        };
        let Response::Stop {
            targets, revision, ..
        } = client.send(msg).await.unwrap()
        else {
            panic!()
        };
        assert_eq!((targets.len(), revision), (2, 1));
        assert!(
            home.current_assignment(plan, &node.consent, &request, &reply)
                .is_err()
        );
        let prior = query();
        assert_eq!(
            (prior.total, prior.intake_closed, prior.execution_confirmed),
            (2, 0, 0)
        );
        let reporter = Reporter::new(&url, &node.proof.pairing, key(node.n + 50)).unwrap();
        let question = reporter.report(2, 0).await.unwrap();
        assert_eq!(question.stop_revision, revision);
        assert!(control.finish());
        reporter
            .report_with(3, revision, question.challenge.as_deref())
            .await
            .unwrap();
        let intake = query();
        assert_eq!(
            (
                intake.intake_closed,
                intake.execution_confirmed,
                intake.handback_confirmed
            ),
            (1, 0, 0)
        );
        let since = Instant::now();
        if loss {
            clock.lost.store(true, Ordering::Release);
        }
        since
    };
    let (local, at) = tokio::join!(driver.finish(), stop_and_lose);
    let elapsed = at.elapsed();
    assert!(!control.interrupt());
    assert!(book.awaiting_ack().unwrap().is_empty());
    let result = if loss {
        assert_eq!(local.outcome, Outcome::Interrupted);
        assert!(local.result.is_err());
        assert!(elapsed < Duration::from_secs(3));
        None
    } else {
        assert_eq!(local.outcome, Outcome::Completed);
        let output = local.result.unwrap();
        let result = job.check_writing(&a.task, &output, &[42.0]).unwrap();
        log.record(Kind::Finished, result.commitment().digest());
        Some((output, result))
    };
    let digest = result
        .as_ref()
        .map(|(_, r)| r.commitment().digest().to_owned())
        .unwrap_or_default();
    let (barrier, floor, begins) = home.managed_stop_barrier(host, &id).unwrap();
    let target = StopTarget::read(home, host, &id).unwrap();
    assert_eq!(&barrier, target.barrier());
    assert_eq!(barrier.grant, log.grant);
    drop(book);
    book = Book::open(&node.local).unwrap();
    let h = log.release(&mut book, unit, local.outcome, &digest);
    if let Some((output, checked)) = result {
        log.record(Kind::Released, &digest);
        let delivery = Delivery {
            grant: log.grant.clone(),
            event: log.entries[3].body.reference(),
            permit: log.permit.clone(),
            role: Role::Generate,
            result: digest,
            bytes: checked.commitment().bytes(),
            issued: now(),
        }
        .sign(&key(node.n + 10))
        .unwrap();
        let proof = WritingProof {
            events: log.entries.clone().try_into().unwrap(),
            delivery,
            handback: h.clone(),
        };
        assert!(run.checked(&proof, &checked, now()));
        assert!(home.accept_writing(&proof, &output).await.is_err());
    }
    let surrender = Surrender {
        grant: log.grant,
        handback: h.body.reference(),
        issued: now(),
    }
    .sign(&key(node.n + 10))
    .unwrap();
    assert_eq!(query().execution_confirmed, 0);
    let report = Cessation {
        barrier: barrier.digest().unwrap(),
        local_barrier: node.consent.local_barrier,
        stage: Stage::Returned,
        exit: h.body.exit.clone(),
        handback: h.body.reference(),
        observed: now(),
    }
    .sign(&key(node.n + 10))
    .unwrap();
    assert!(report.body.observed >= begins);
    let restored = Book::open(&node.local).unwrap();
    restored
        .check_stop_return(&node.local, &run, &barrier, floor, &h, &report)
        .unwrap();
    let seal = Attestation {
        cessation: report.body.reference(),
        issued: now(),
    }
    .sign(&key(node.n + 20))
    .unwrap();
    let proof = Proof { report, seal };
    assert!(
        restored
            .queue_stop_return(&node.local, &run, &target, &h, &proof)
            .unwrap()
    );
    assert!(restored.forward_stop(&node.local, home, host).is_err());
    assert_eq!(query().execution_confirmed, 0);
    drop(restored);
    assert!(home.reconcile_own(&h, Some(&surrender)).unwrap());
    assert!(!home.reconcile_own(&h, Some(&surrender)).unwrap());
    let reconnected = Book::open(&node.local).unwrap();
    assert_eq!(
        reconnected.forward_stop(&node.local, home, host),
        Ok(Some(true))
    );
    assert_eq!(reconnected.forward_stop(&node.local, home, host), Ok(None));
    assert!(!home.record_managed_stop(host, &id, &proof).unwrap());
    let final_view = query();
    assert_eq!(
        (
            final_view.intake_closed,
            final_view.execution_confirmed,
            final_view.exit_unconfirmed,
            final_view.handback_confirmed
        ),
        (1, 1, 1, 1)
    );
    let db = Connection::open_with_flags(
        home.config().data_dir.join("guild.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let totals:(u32,u32,u32,f64)=db.query_row("SELECT
        (SELECT COUNT(*) FROM managed_receipts),(SELECT COUNT(*) FROM managed_attempts),
        (SELECT COUNT(*) FROM managed_attempts WHERE state='surrendered'),(SELECT SUM(ncu) FROM members)",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(totals, (0, 1, 1, 0.0));
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    eprintln!(
        "owner finish trial={cycle} reservation_lost={loss} outcome={:?} after={elapsed:?} intake=1/2 exit=1/2 handback=1/2 accepted=0",
        local.outcome
    );
}

#[tokio::test]
#[ignore = "requires an idle Apple GPU and the pinned offline MLX fixture"]
async fn mlx_closed_intake_and_a_disconnected_second_station_keep_one_exit_unknown() {
    for i in 1..=3 {
        stop_and_reap(false, i).await;
        stop_and_reap(true, i).await;
    }
}
