mod closed;
mod observer;
use super::*;
use crate::setup::reservations::tests::pilot::evidence::custodian;
use hearth_client::{
    document::Signed,
    managed::{
        Delivery, Ending as End, Event, Handback, Kind, OwnerRun, StartReport, Surrender,
        WritingProof,
        view::{Inspect, Phase, Readout},
    },
};
use hearth_daemon::watchdog::Outcome;
use sha2::{Digest, Sha256};
use std::{io::Write, os::unix::fs::OpenOptionsExt};

struct Journal<'a> {
    node: &'a Node,
    grant: String,
    permit: String,
    entries: Vec<Signed<Event>>,
}

impl<'a> Journal<'a> {
    fn new(node: &'a Node, award: &Award) -> Self {
        let mut log = Self {
            node,
            grant: award.grant.body.reference(),
            permit: award.permit.body.reference(),
            entries: vec![],
        };
        log.record(Kind::Claim, "");
        log
    }

    fn record(&mut self, kind: Kind, result: &str) {
        let sequence = self.entries.len() as u32 + 1;
        let previous = self
            .entries
            .last()
            .map_or_else(|| self.grant.clone(), |e| e.body.reference());
        let event = Event {
            grant: self.grant.clone(),
            sequence,
            previous,
            permit: self.permit.clone(),
            kind,
            stop: String::new(),
            local_barrier: self.node.consent.local_barrier,
            stop_revision: self.node.consent.stop_revision,
            result: result.into(),
            observed: now(),
        }
        .sign(&key(self.node.n + 10))
        .unwrap();
        let dir = self.node.local.host_directory();
        let path = dir.join(format!("{}-{sequence}.json", self.grant));
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(&serde_json::to_vec(&event).unwrap())
            .unwrap();
        file.sync_all().unwrap();
        fs::File::open(dir).unwrap().sync_all().unwrap();
        let stored: Signed<Event> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(stored, event);
        self.entries.push(stored);
    }

    fn start(&mut self, home: &Broker) {
        self.record(Kind::Started, "");
        let pair = StartReport {
            claim: self.entries[0].clone(),
            started: self.entries[1].clone(),
        };
        assert!(home.note_start(&pair).unwrap());
        assert!(!home.note_start(&pair).unwrap());
    }

    fn release(
        &self,
        book: &mut Book,
        unit: Fingerprint,
        outcome: Outcome,
        digest: &str,
    ) -> Signed<Handback> {
        let ending = match outcome {
            Outcome::Completed if !digest.is_empty() => End::Finished,
            Outcome::Interrupted if digest.is_empty() => End::Interrupted,
            _ => panic!("no matched child exit"),
        };
        let reservation = book.outstanding().unwrap().unwrap();
        let target = book.target(&reservation).unwrap();
        assert_eq!(target.unit, Some(unit));
        assert_eq!(target.attempt.map(hex::encode), Some(self.grant.clone()));
        let observed = now();
        let payload = hearth_core::SigningPayload::new("hearth/test/mlx-exit/v1")
            .field(&self.grant)
            .field(unit)
            .field(digest)
            .field(observed.to_be_bytes());
        let exit = Exit {
            target,
            ending: Ending::Reaped,
            proof: Sha256::digest(payload.as_bytes()).into(),
        };
        let mut host = custodian(self.node, exit);
        assert_eq!(book.record_exit(&reservation, &host).unwrap(), exit);
        assert_eq!(book.outstanding().unwrap(), Some(reservation));
        let receipt = book.hand_back(&reservation, &mut host).unwrap();
        assert!(book.outstanding().unwrap().is_none());
        Handback {
            grant: self.grant.clone(),
            reservation: reservation.commitment(),
            unit: hex::encode(unit),
            ending,
            result: digest.into(),
            exit: hex::encode(exit.proof),
            confirmation: hex::encode(receipt.confirmation),
            observed,
        }
        .sign(&key(self.node.n + 20))
        .unwrap()
    }
}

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
    let mut lab = Pilot::with_manifest(1, false, fixture).await;
    let runner = local_runner(&lab);
    let node = &mut lab.nodes[0];
    let plan = &lab.plan;
    let config = lab.home.config().clone();
    let reboot = || {
        Arc::new(
            Broker::open(config.clone())
                .unwrap()
                .with_device_control()
                .unwrap(),
        )
    };
    let mut home = lab.home;
    let job = plan.verified().unwrap();
    let mut receipts = std::collections::BTreeSet::new();
    for (index, (shard, attempt)) in [(0, 1), (1, 1), (1, 2), (2, 1), (3, 1)]
        .into_iter()
        .enumerate()
    {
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
            home = reboot();
            assert_eq!(phase(&home, plan, shard), Phase::StartReported);
            assert!(home.reconcile_own(&h, Some(&surrender)).unwrap());
            drop(home);
            home = reboot();
            assert!(!home.reconcile_own(&h, Some(&surrender)).unwrap());
            duplicate_start(&home, &announcement, node.n);
            assert_eq!(phase(&home, plan, shard), Phase::Retry);
            continue;
        }

        let local = if let Some((mut feed, observer)) = monitor {
            let mut checks = 0;
            let mut completion = std::pin::pin!(driver.finish());
            let output = loop {
                tokio::select! {
                    result=&mut completion=>break result,
                    _=tokio::time::sleep(Duration::from_millis(100))=>{
                        if feed.refresh(&observer).is_err(){break completion.await;}
                        checks+=1;
                    }
                }
            };
            assert!(checks >= 2);
            assert!(feed.refresh(&observer).is_err());
            eprintln!("shard {shard} attempt {attempt} fresh observations={checks}");
            output
        } else {
            driver.finish().await
        };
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
        home = reboot();
        assert_eq!(phase(&home, plan, shard), Phase::StartReported);
        let ack = home
            .accept_writing(&waiting.proof, &waiting.output)
            .await
            .unwrap();
        drop(staged);
        drop(home);
        home = reboot();
        duplicate_start(&home, &announcement, node.n);
        assert_eq!(phase(&home, plan, shard), Phase::PendingAudit);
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
        assert_eq!(phase(&home, plan, shard), Phase::PendingAudit);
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
}
