mod closed;
mod observer;
use super::super::journal::Journal;
use super::*;
use crate::setup::reservations::tests::pilot::evidence::custodian;
use hearth_client::managed::{
    Delivery, Kind, OwnerRun, StartReport, Surrender, WritingProof,
    view::{Inspect, Phase, Readout},
};
use hearth_daemon::watchdog::Outcome;
use progress::Review;

fn duplicate_start(home: &Broker, original: &StartReport, n: u8) {
    assert!(!home.note_start(original).unwrap());
    let mut later = original.clone();
    later.started.body.observed += 1;
    later.started = later.started.body.sign(&key(n + 10)).unwrap();
    assert!(home.note_start(&later).is_err());
    assert!(!home.note_start(original).unwrap());
}

fn phase(home: &Broker, plan: &OwnerPlan, index: u32) -> Phase {
    let status = home
        .managed_view(
            &plan.order.body.provider,
            &Inspect::Status {
                job: plan.order.body.job.clone(),
                from: index,
            },
        )
        .unwrap();
    let Readout::Status { page } = status.data else {
        panic!()
    };
    page.rows[0].phase
}

#[tokio::test]
#[ignore = "requires the fixed MLX driver, a local model and an isolated owner queue"]
async fn one_real_writer_retries_one_interruption_and_returns_four_results_once() {
    retry(Review::Internal).await;
}

#[tokio::test]
#[ignore = "requires the fixed MLX driver, local model, matching hearth binary and Python 3"]
async fn agent_observes_an_interrupted_mlx_job_through_all_four_receipts() {
    retry(Review::Reader).await;
}

#[tokio::test]
#[ignore = "requires the fixed MLX driver, local model, matching hearth binary and Python 3"]
async fn audit_expiry_after_one_mlx_receipt_survives_restart_and_replay() {
    retry(Review::ShortenNextWindow).await;
}

async fn retry(review: Review) {
    let mut lab = Pilot::with_manifest(1, false, fixture).await;
    let runner = local_runner(&lab);
    let node = &mut lab.nodes[0];
    let plan = &lab.plan;
    let config = lab.home.config().clone();
    let reboot = |shorten: bool| {
        let mut next = config.clone();
        if shorten {
            next.policy.audit_window_hours = 0;
        }
        Arc::new(Broker::open(next).unwrap().with_device_control().unwrap())
    };
    let mut home = lab.home;
    let job = plan.verified().unwrap();
    let mut receipts = std::collections::BTreeSet::new();
    progress::observe(&home, plan, 0, review).await;
    for (index, (shard, attempt)) in [(0, 1), (1, 1), (1, 2), (2, 1), (3, 1)]
        .into_iter()
        .enumerate()
    {
        report_ready(&home, node, index as u32 + 2).await;
        let (mut book, held, request, reply) = node.poll(&home, plan, index as u8 + 1);
        let run = OwnerRun {
            plan,
            policy: &node.consent,
            request: &request,
            reply: &reply,
        };
        let a = reply.award.as_ref().unwrap();
        assert_eq!((a.task.shard, a.grant.body.attempt), (shard, attempt));
        assert_eq!(phase(&home, plan, shard), Phase::Assigned);
        let mut log = Journal::new(node, a);
        let started = Instant::now();
        let source = Assignment {
            home: &home,
            plan,
            request: &request,
            reply: &reply,
        };
        let fresh = matches!(index, 0 | 2 | 4);
        let (running, monitor) = begin(
            node,
            &mut book,
            held,
            source,
            &runner,
            fresh.then(|| NonZeroU64::new(650).unwrap()),
        )
        .await;
        let Running {
            driver,
            control,
            clock,
            unit,
        } = running;
        let monitoring = monitor.map(|(mut feed, changes)| {
            let (stop, done) = mpsc::channel::<()>();
            let watch = std::thread::spawn(move || {
                let mut checks = 0;
                while matches!(
                    done.recv_timeout(Duration::from_millis(100)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    if feed.refresh().is_err() {
                        break;
                    }
                    checks += 1;
                }
                (checks, feed)
            });
            (stop, watch, changes)
        });
        log.start(&home);
        let announcement = StartReport {
            claim: log.entries[0].clone(),
            started: log.entries[1].clone(),
        };
        assert_eq!(phase(&home, plan, shard), Phase::StartReported);
        assert_eq!(Arc::strong_count(&home), 1);
        drop(home);
        if index == 1 {
            let lose = async {
                tokio::time::sleep(Duration::from_millis(450)).await;
                clock.lost.store(true, Ordering::Release);
                Instant::now()
            };
            let (local, at) = tokio::join!(driver.finish(), lose);
            eprintln!(
                "shard {shard} attempt {attempt} reaped after {:?}",
                at.elapsed()
            );
            assert!(!control.interrupt());
            assert_eq!(local.outcome, Outcome::Interrupted);
            assert!(local.result.is_err());
            assert!(book.awaiting_ack().unwrap().is_empty());
            drop(book);
            let mut book = Book::open(&node.local).unwrap();
            let h = log.release(&mut book, unit, local.outcome, "");
            let surrender = Surrender {
                grant: log.grant,
                handback: h.body.reference(),
                issued: now(),
            }
            .sign(&key(node.n + 10))
            .unwrap();
            book.verified_return(&request, &reply, &h, now()).unwrap();
            home = reboot(false);
            assert_eq!(phase(&home, plan, shard), Phase::StartReported);
            assert!(home.reconcile_own(&h, Some(&surrender)).unwrap());
            drop(home);
            home = reboot(false);
            assert!(!home.reconcile_own(&h, Some(&surrender)).unwrap());
            duplicate_start(&home, &announcement, node.n);
            assert_eq!(phase(&home, plan, shard), Phase::Retry);
            progress::observe(&home, plan, index + 1, review).await;
            continue;
        }

        let local = driver.finish().await;
        if let Some((stop, watch, _changes)) = monitoring {
            drop(stop);
            let (checks, mut feed) = watch.join().unwrap();
            eprintln!("shard {shard} attempt {attempt} fresh observations={checks}");
            assert!(checks >= 2);
            assert!(feed.refresh().is_err());
        }
        assert_eq!(local.outcome, Outcome::Completed);
        assert!(!control.interrupt());
        let raw = local.result.unwrap();
        let result = job
            .check_writing(&a.task, &raw, &[42.0 + f64::from(shard)])
            .unwrap();
        let c = result.commitment();
        log.record(Kind::Finished, c.digest());
        let handback = log.release(&mut book, unit, local.outcome, c.digest());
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
        assert!(book.stage(&run, &proof, &raw, &result, now()).unwrap());
        drop(book);
        let staged = Book::open(&node.local).unwrap();
        let waiting = staged.pending_writing(&log.grant).unwrap().unwrap();
        assert_eq!(waiting.proof, proof);
        assert_eq!(waiting.output, raw);
        let expired = review == Review::ShortenNextWindow && shard != 0;
        let expected = if expired {
            Phase::AuditExpired
        } else {
            Phase::PendingAudit
        };
        home = reboot(expired);
        assert_eq!(phase(&home, plan, shard), Phase::StartReported);
        let ack = home
            .accept_writing(&waiting.proof, &waiting.output)
            .await
            .unwrap();
        drop(staged);
        drop(home);
        home = reboot(false);
        duplicate_start(&home, &announcement, node.n);
        assert_eq!(phase(&home, plan, shard), expected);
        let mut recovered = Book::open(&node.local).unwrap();
        let pending = recovered.pending_writing(&log.grant).unwrap().unwrap();
        let same = home
            .accept_writing(&pending.proof, &pending.output)
            .await
            .unwrap();
        assert_eq!(same, ack);
        assert!(recovered.acknowledge(&pending, &same).unwrap());
        assert!(recovered.awaiting_ack().unwrap().is_empty());
        assert!(receipts.insert(same.body.delivery));
        progress::observe(&home, plan, index + 1, review).await;
        assert_eq!(phase(&home, plan, shard), expected);
        eprintln!(
            "shard {shard} attempt {attempt} received {} after {:?}",
            c.digest(),
            started.elapsed()
        );
    }
    assert_eq!(receipts.len(), 4);
    let db = Connection::open_with_flags(
        home.config().data_dir.join("guild.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let counts: (u32, u32, u32, u32, f64) = db
        .query_row(
            "SELECT
        (SELECT count(*) FROM managed_receipts WHERE audit='waiting'),
        (SELECT count(*) FROM managed_attempts WHERE returned_ms IS NULL),
        (SELECT count(*) FROM managed_attempts WHERE state='surrendered'),
        (SELECT count(*) FROM members), (SELECT sum(ncu) FROM members)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(counts, (4, 0, 1, 1, 0.0));
    progress::check_windows(&db, review);
}
