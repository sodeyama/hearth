use super::super::{arm, journal::Journal};
use super::*;
use hearth_client::managed::{Delivery, Kind};
use hearth_core::ShardOutput;
use hearth_daemon::{TextRunner, VllmRuntime, watchdog::Outcome};
use std::collections::BTreeSet;

async fn report(home: &Arc<Broker>, node: &Node, sequence: u32) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(home.clone(), listener, async {
        let _ = done.await;
    }));
    Reporter::new(&url, &node.proof.pairing, key(node.n + 50))
        .unwrap()
        .report(sequence, 0)
        .await
        .unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}

fn before(stamp: i64) {
    let now = now();
    assert!(stamp <= now + 500);
    if stamp > now {
        std::thread::sleep(Duration::from_millis((stamp - now) as u64 + 1));
    }
}

fn authorize(home: &Broker, node: &Node, run: &OwnerRun<'_>) {
    use Step::*;
    let grant = run.reply.award.as_ref().unwrap().grant.body.reference();
    let query = |turn, step| {
        let q: Query = receive();
        assert_eq!(q.step, step);
        assert_eq!(q.turn, turn);
        assert_eq!(q.grant, grant);
    };
    for i in 1..=4 {
        query(i, if i <= 2 { Current } else { Admit });
        let device: Registered = home
            .current_assignment(run.plan, run.policy, run.request, run.reply)
            .unwrap();
        let enrolled = home.enrollment_time(&run.policy.host, &node.proof).unwrap();
        if i > 2 {
            home.with_launch_authority(run.plan, run.policy, run.request, run.reply, || ())
                .unwrap();
        }
        if i == 4 && scenario() == Case::Late {
            std::thread::sleep(Duration::from_millis(360));
        }
        transmit(&(&grant, device, enrolled));
    }
}

fn restart(home: Arc<Broker>) -> Arc<Broker> {
    let config = home.config().clone();
    assert_eq!(Arc::strong_count(&home), 1);
    drop(home);
    Arc::new(Broker::open(config).unwrap().with_device_control().unwrap())
}

async fn remote(lab: &mut Pilot, shard: u32) -> Option<String> {
    let node = &lab.nodes[1];
    let plan = &lab.plan;
    let home = &lab.home;
    let policy = &node.consent;
    let request: Request = receive();
    before(request.poll.body.issued);
    assert_eq!(&request.hold.body.host, &policy.host);
    let reply = home.poll_managed(&request).unwrap();
    assert_eq!(home.poll_managed(&request).unwrap(), reply);
    let a = reply.award.as_ref().unwrap();
    assert_eq!((a.task.shard, a.grant.body.attempt), (shard, 1));
    assert_eq!(a.task.runtime, VllmRuntime::reference());
    let run = OwnerRun {
        plan,
        policy,
        request: &request,
        reply: &reply,
    };
    transmit(&reply);
    authorize(home, node, &run);
    let report: Option<StartReport> = receive();
    if let Some(ref start) = report {
        before(start.started.body.observed);
        assert!(home.note_start(start).unwrap());
    }
    let grant = a.grant.body.reference();
    let stop = shard == 2 && report.is_some();
    transmit(&(&grant, stop));
    if stop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(
            home.withdraw_permission(&policy.host, &request.poll.body.offer)
                .unwrap()
        );
        assert!(
            home.current_assignment(plan, policy, &request, &reply)
                .is_err()
        );
        transmit(&grant);
    }
    let result = match receive::<Finish>() {
        Finish::Interrupted(loss) => {
            let (h, s) = *loss;
            before(s.body.issued);
            assert_eq!(h.body.grant, grant);
            assert!(h.body.result.is_empty());
            assert!(home.reconcile_own(&h, Some(&s)).unwrap());
            assert!(!home.reconcile_own(&h, Some(&s)).unwrap());
            assert!(
                home.current_assignment(plan, policy, &request, &reply)
                    .is_err()
            );
            transmit(&grant);
            eprintln!("writer=container shard={shard} attempt=1 interrupted no output");
            None
        }
        Finish::Completed(p) => {
            assert!(!stop && report.is_some());
            let p = *p;
            before(p.proof.delivery.body.issued);
            assert_eq!(p.proof.delivery.body.grant, grant);
            let output = ShardOutput {
                bytes: p.bytes,
                metrics: p.metrics,
            };
            let ack: Signed<Accepted> = home.accept_writing(&p.proof, &output).await.unwrap();
            assert!(run.recorded(&p.proof, &output, Some(&ack)));
            assert_eq!(home.accept_writing(&p.proof, &output).await.unwrap(), ack);
            transmit(&ack);
            eprintln!(
                "writer=container shard={shard} attempt=1 accepted {}",
                ack.body.delivery
            );
            Some(ack.body.delivery)
        }
    };
    let returned: (String, u32) = receive();
    assert_eq!(returned, ("returned".to_string(), shard));
    assert_eq!(report.is_some(), scenario() != Case::Late);
    result
}

async fn local(lab: &mut Pilot, runner: &TextRunner<MlxRuntime>, shard: u32) -> String {
    let plan = &lab.plan;
    let home = &lab.home;
    let node = &mut lab.nodes[0];
    let (mut book, held, r, d) = node.poll(home, plan, shard as u8 + 1);
    let run = OwnerRun {
        plan,
        policy: &node.consent,
        request: &r,
        reply: &d,
    };
    let a = d.award.as_ref().unwrap();
    let attempt = if shard == 2 { 2 } else { 1 };
    assert_eq!((a.task.shard, a.grant.body.attempt), (shard, attempt));
    assert_eq!(a.task.runtime, MlxRuntime::reference());
    let mut log = Journal::new(node, a);
    let source = Assignment {
        home,
        plan,
        request: &r,
        reply: &d,
    };
    let active = arm::launch(node, &mut book, held, source, runner).await;
    log.start(home);
    let finished = active.driver.finish().await;
    assert_eq!(finished.outcome, Outcome::Completed);
    let raw = finished.result.unwrap();
    let checked = plan
        .verified()
        .unwrap()
        .check_writing(&a.task, &raw, &[42.0 + f64::from(shard)])
        .unwrap();
    let c = checked.commitment();
    log.record(Kind::Finished, c.digest());
    let handback = log.release(&mut book, active.unit, finished.outcome, c.digest());
    log.record(Kind::Released, c.digest());
    let delivery = Delivery {
        grant: log.grant.clone(),
        event: log.entries[3].body.reference(),
        permit: log.permit,
        role: Role::Generate,
        result: c.digest().into(),
        bytes: c.bytes(),
        issued: now(),
    }
    .sign(&key(node.n + 10))
    .unwrap();
    let proof = WritingProof {
        events: log.entries.try_into().unwrap(),
        delivery,
        handback,
    };
    assert!(book.stage(&run, &proof, &raw, &checked, now()).unwrap());
    let ack = home.accept_writing(&proof, &raw).await.unwrap();
    drop(book);
    let mut book = Book::open(&node.local).unwrap();
    let pending = book.pending_writing(&log.grant).unwrap().unwrap();
    assert_eq!(
        home.accept_writing(&pending.proof, &pending.output)
            .await
            .unwrap(),
        ack
    );
    assert!(book.acknowledge(&pending, &ack).unwrap());
    assert!(book.awaiting_ack().unwrap().is_empty());
    eprintln!(
        "writer=mlx shard={shard} attempt={attempt} accepted {}",
        ack.body.delivery
    );
    ack.body.delivery
}

#[tokio::test]
#[ignore = "requires an authenticated private link to a separate fixed writer and the local pinned MLX writer"]
async fn paired_owner_controller() {
    isolated();
    let pins = [
        (MlxRuntime::reference(), 4),
        (VllmRuntime::reference(), 12),
        (MlxRuntime::reference(), 4),
    ];
    let mut lab = Pilot::with_selection(&pins, 2, false, Some(nvidia_pool()), fixture).await;
    let runner = arm::local_runner(&lab);
    let n = &lab.nodes[1];
    transmit(&Setup {
        plan: lab.plan.clone(),
        policy: n.consent.clone(),
        proof: n.proof.clone(),
        enrolled: n.enrolled,
    });
    let mut accepted = BTreeSet::new();
    let first = remote(&mut lab, 0).await;
    if scenario() != Case::Normal {
        assert!(first.is_none());
        lab.home = restart(lab.home);
        let db = Connection::open_with_flags(
            lab.home.config().data_dir.join("guild.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let stats: (u32, u32, u32, u32) = db
            .query_row(
                "SELECT
            (SELECT count(*) FROM managed_receipts),
            (SELECT count(*) FROM managed_attempts WHERE returned_ms IS NULL),
            (SELECT count(*) FROM managed_attempts WHERE state='surrendered'),
            (SELECT count(*) FROM managed_starts)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(stats, (0, 0, 1, u32::from(scenario() != Case::Late)));
        eprintln!("receipts, outstanding, surrendered, starts = {stats:?}");
        return;
    }
    assert!(accepted.insert(first.unwrap()));
    lab.home = restart(lab.home);
    report(&lab.home, &lab.nodes[0], 2).await;
    assert!(accepted.insert(local(&mut lab, &runner, 1).await));
    report(&lab.home, &lab.nodes[1], 2).await;
    assert!(remote(&mut lab, 2).await.is_none());
    lab.home = restart(lab.home);
    let owner = &lab.plan.order.body.provider;
    assert_eq!(
        lab.home
            .owner_plan(owner, &lab.plan.order.body.reference())
            .unwrap(),
        lab.plan
    );
    for i in [2, 3] {
        assert!(accepted.insert(local(&mut lab, &runner, i).await));
    }
    assert_eq!(accepted.len(), 4);
    lab.home = restart(lab.home);
    let db = Connection::open_with_flags(
        lab.home.config().data_dir.join("guild.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let stats: (u32, u32, u32, u32, f64) = db
        .query_row(
            "SELECT
        (SELECT count(*) FROM managed_receipts WHERE audit='waiting'),
        (SELECT count(*) FROM managed_attempts WHERE returned_ms IS NULL),
        (SELECT count(*) FROM managed_attempts WHERE state='surrendered'),
        (SELECT count(*) FROM members),(SELECT sum(ncu) FROM members)",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(stats, (4, 0, 1, 1, 0.0));
    eprintln!("pending audit, outstanding holds, surrendered, members, NCU = {stats:?}");
}
