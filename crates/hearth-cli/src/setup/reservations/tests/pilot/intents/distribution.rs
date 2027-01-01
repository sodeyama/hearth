use super::*;
use crate::setup::reservations::intents::Claimed;
use hearth_client::managed::{
    Ending as Outcome, Surrender,
    trial::{Delay, Distribution, Estimate, TrialPoll, TrialReply},
    view::{Inspect, Page, Readout},
};
use hearth_daemon::VllmRuntime;

mod budget;

impl Lab {
    async fn gpu_pair() -> Self {
        let writers = [
            (MlxRuntime::reference(), 4),
            (VllmRuntime::reference(), 4),
            (VllmRuntime::reference(), 4),
        ];
        let pilot = Pilot::stage(&writers, 2, false, None, comparison, false).await;
        let mut lab = Self::admit(pilot);
        assert_eq!(lab.pilot.outside.len(), 1);
        let doc = &lab.doc;
        let receipt = &lab.receipt;
        let mut tried = 0;
        lab.pilot.poll_outside(|home, node, req| {
            tried += 1;
            let i = doc.intent();
            assert!(!doc.plan.order.body.offers.contains(&req.hold.body.offer));
            let claim = Dispatch {
                admission: receipt.body.admission.clone(),
                order: i.order.clone(),
                job: i.job.clone(),
                intent: store::id().unwrap(),
                poll: req.poll.body.reference(),
                minimum_ms: 10_000 + BUDGET.get(),
            }
            .sign(&key(node.n + 10))
            .unwrap();
            let endorsement = Endorsement::attest(&claim, req, &key(node.n + 20)).unwrap();
            let excluded = TrialPoll {
                claim,
                endorsement,
                request: req.clone(),
            };
            assert!(excluded.authentic());
            assert!(!excluded.matches(doc, receipt, &node.consent));
            assert!(home.dispatch_trial(&excluded).is_err());
        });
        assert_eq!(tried, 1);
        lab
    }

    fn distribution(&self) -> Distribution {
        let estimates = self
            .doc
            .plan
            .order
            .body
            .offers
            .iter()
            .map(|offer| Estimate {
                offer: offer.clone(),
                minimum_ms: 10_000 + BUDGET.get(),
            })
            .collect::<Vec<_>>();
        self.pilot
            .home
            .trial_distribution(&self.doc, &self.receipt, &estimates)
            .unwrap()
    }

    fn page(&self) -> Page {
        let i = self.doc.intent();
        let view = self
            .pilot
            .home
            .managed_view(
                &i.owner,
                &Inspect::Status {
                    job: i.job.clone(),
                    from: 0,
                },
            )
            .unwrap();
        let Readout::Status { page } = view.data else {
            panic!()
        };
        page
    }

    fn restart(&mut self) {
        let mut cfg: GuildConfig =
            toml::from_str("domain='home.example'\ndata_dir='.'\napproved_runtimes=[]").unwrap();
        cfg.data_dir = self.pilot._dir.path().join("home");
        cfg.approved_runtimes = vec![MlxRuntime::reference(), VllmRuntime::reference()];
        self.pilot.home = Arc::new(Broker::open(cfg).unwrap().with_device_control().unwrap());
    }
}

struct Reserved {
    index: usize,
    host: Worker,
    claim: Claimed,
    poll: TrialPoll,
}

impl Reserved {
    fn new(lab: &Lab, index: usize) -> Self {
        Self::reserve(index, lab.host(index))
    }

    fn reserve(index: usize, mut host: Worker) -> Self {
        let mut book = host.open();
        let claim = host.claim(&mut book);
        let poll = host.prepare(&mut book, &claim);
        Self {
            index,
            host,
            claim,
            poll,
        }
    }

    fn answer(&self, l: &Lab) -> TrialReply {
        let b = &l.pilot.home;
        let reply = b.dispatch_trial(&self.poll).unwrap();
        assert!(reply.matches(&self.poll, &l.doc, &l.receipt, &self.host.source.policy));
        assert_eq!(
            reply.decision.award.as_ref().unwrap().task.runtime,
            self.host.source.policy.runtime
        );
        reply
    }

    fn release(self, lab: &mut Lab, reply: &TrialReply) -> Worker {
        let mut book = self.host.open();
        let item = self.claim.intent();
        let h = self.host.holder();
        let ctrl = &lab.pilot.home;
        assert_eq!(
            book.recover_dispatch(h, item, ctrl, &key(h.device[0] + 10))
                .unwrap()
                .as_ref(),
            Some(reply)
        );
        let node = &mut lab.pilot.nodes[self.index];
        node.local = self.host.local.clone();
        let proof = evidence::returned(
            &mut book,
            node,
            &reply.decision,
            Outcome::NoStart,
            String::new(),
            now(),
        );
        let receipt = book
            .verified_return(&self.poll.request, &reply.decision, &proof, now())
            .unwrap();
        let surrender = Surrender {
            grant: proof.body.grant.clone(),
            handback: proof.body.reference(),
            issued: now(),
        }
        .sign(&key(node.n + 10))
        .unwrap();
        book.schedule(h)
            .unwrap()
            .acknowledge(*self.claim.reservation(), receipt)
            .unwrap();
        book.retain_surrender(h, item, &proof, &surrender).unwrap();
        book.settle_surrender(h, item, ctrl, &key(h.device[0] + 10))
            .unwrap();
        assert!(book.pending_intent(h).unwrap().is_none());
        assert!(book.outstanding().unwrap().is_none());
        self.host
    }
}

#[tokio::test]
async fn three_paired_devices_two_selected_writers_and_four_rollout_shards() {
    let mut l = Lab::gpu_pair().await;
    let start = l.distribution();
    assert_eq!((start.open, start.outstanding), (4, 0));
    assert_eq!(start.offers.len(), 2);
    assert!(
        start
            .offers
            .iter()
            .all(|v| v.delay == Delay::AwaitingReservation)
    );
    let second = Reserved::new(&l, 1);
    let first = Reserved::new(&l, 0);
    let r2 = second.answer(&l);
    let r1 = first.answer(&l);
    let a = &r2.decision.award.as_ref().unwrap().task;
    let b = &r1.decision.award.as_ref().unwrap().task;
    assert_eq!((a.shard, a.start, a.end), (0, 0, 3));
    assert_eq!((b.shard, b.start, b.end), (1, 3, 6));
    assert_ne!(a.slot, b.slot);
    let full = l.distribution();
    assert_eq!((full.open, full.outstanding), (2, 2));
    assert!(full.offers.iter().all(|v| v.delay == Delay::PoolBusy));
    let page = l.page();
    assert_eq!(page.targets.len(), 2);
    for (i, device) in [(0, 1), (1, 0)] {
        let observed = page.rows[i].last.as_ref().unwrap();
        assert_eq!(
            observed.device,
            l.pilot.nodes[device].consent.host.device.target
        );
        assert!(observed.start.is_none());
    }
    assert!(page.rows[2..].iter().all(|r| r.last.is_none()));
    l.restart();
    assert_eq!(l.page(), page);
    assert_eq!(second.answer(&l), r2);
    assert_eq!(first.answer(&l), r1);
    eprintln!("4 shards: VLLM 0..3, MLX 3..6, queued 6..12, both pools busy, no launches");
    second.release(&mut l, &r2);
    first.release(&mut l, &r1);
    let closed = l.distribution();
    assert_eq!((closed.open, closed.outstanding), (4, 0));
}

#[tokio::test]
async fn two_controllers_serialize_independent_polls_from_both_workers() {
    let mut lab = Lab::gpu_pair().await;
    let a = Reserved::new(&lab, 0);
    let b = Reserved::new(&lab, 1);
    let old = lab.pilot.home.clone();
    lab.restart();
    let other = &lab.pilot.home;
    let ready = std::sync::Barrier::new(2);
    let (left, right) = std::thread::scope(|scope| {
        let task = scope.spawn(|| {
            ready.wait();
            old.dispatch_trial(&a.poll).unwrap()
        });
        ready.wait();
        let r = other.dispatch_trial(&b.poll).unwrap();
        (task.join().unwrap(), r)
    });
    drop(old);
    let mut indices = [&left, &right].map(|r| r.decision.award.as_ref().unwrap().task.shard);
    indices.sort_unstable();
    assert_eq!(indices, [0, 1]);
    assert_eq!(a.answer(&lab), left);
    assert_eq!(b.answer(&lab), right);
    let occupied = lab.distribution();
    assert_eq!((occupied.open, occupied.outstanding), (2, 2));
    assert_eq!(lab.page().counts.held, 2);
    a.release(&mut lab, &left);
    b.release(&mut lab, &right);
    assert_eq!(lab.distribution().outstanding, 0);
}

impl Reserved {
    fn resume(lab: &Lab, index: usize, host: Worker, seq: u8) -> Self {
        Self::reserve(index, Self::next_host(lab, index, host, seq))
    }

    fn next_host(lab: &Lab, index: usize, mut host: Worker, seq: u8) -> Worker {
        let proposal = lab.pilot.nodes[index].proposal(seq, 120_000);
        host.source.reservation = proposal;
        host.local.observed = None;
        let elapsed = proposal.begins_ms - host.local.at.unix_ms;
        host.local.at.monotonic_ms += u64::try_from(elapsed).unwrap();
        host.local.at.unix_ms = proposal.begins_ms;
        host
    }
}

#[tokio::test]
async fn a_new_machine_can_retry_only_an_open_shard_and_cannot_reset_the_failure_limit() {
    let mut lab = Lab::gpu_pair().await;
    let left = Reserved::new(&lab, 0);
    let one = left.answer(&lab);
    lab.restart();
    let right = Reserved::new(&lab, 1);
    let two = right.answer(&lab);
    let grant = |reply: &TrialReply| {
        let a = reply.decision.award.as_ref().unwrap();
        (a.grant.body.shard, a.grant.body.attempt)
    };
    assert_eq!(grant(&one), (0, 1));
    assert_eq!(grant(&two), (1, 1));
    assert_eq!(left.answer(&lab), one);
    assert_eq!((lab.page().counts.held, lab.page().counts.open), (2, 2));
    let held = lab.page().rows[1].last.clone().unwrap();
    let first = left.release(&mut lab, &one);
    lab.restart();
    assert!(held.returned.is_none());
    assert_eq!(lab.page().rows[1].last.as_ref(), Some(&held));
    assert_eq!(lab.distribution().open, 3);
    let second = right.release(&mut lab, &two);
    let retry = Reserved::resume(&lab, 1, second, 2);
    let three = retry.answer(&lab);
    assert_eq!(grant(&three), (0, 2));
    let h = lab.page().rows[0].last.clone().unwrap();
    assert_eq!(h.device, lab.pilot.nodes[1].consent.host.device.target);
    assert_eq!(h.attempt, 2);
    let second = retry.release(&mut lab, &three);
    lab.restart();
    let retry = Reserved::resume(&lab, 0, first, 2);
    let four = retry.answer(&lab);
    assert_eq!(grant(&four), (0, 3));
    retry.release(&mut lab, &four);
    lab.restart();
    let capped = lab.page();
    assert_eq!(
        (
            capped.counts.open,
            capped.counts.exhausted,
            capped.counts.held
        ),
        (3, 1, 0)
    );
    let other = Reserved::resume(&lab, 1, second, 3);
    let five = other.answer(&lab);
    assert_eq!(grant(&five), (1, 2));
    assert_eq!(lab.page().rows[0], capped.rows[0]);
    other.release(&mut lab, &five);
    assert_eq!(lab.distribution().outstanding, 0);
}

#[tokio::test]
async fn one_remaining_shard_leaves_the_other_host_waiting_until_its_unused_booking_is_returned() {
    let writers = vec![(MlxRuntime::reference(), 4); 2];
    let pilot = Pilot::stage(
        &writers,
        2,
        false,
        None,
        |text, _| text.replace("shard_size = 4", "shard_size = 16"),
        false,
    )
    .await;
    let mut lab = Lab::admit(pilot);
    let first = Reserved::new(&lab, 0);
    let second = Reserved::new(&lab, 1);
    let grant = first.answer(&lab);
    let waiting = lab.distribution();
    assert_eq!((waiting.open, waiting.outstanding), (0, 1));
    assert_eq!(waiting.offers[0].delay, Delay::PoolBusy);
    assert_eq!(waiting.offers[1].delay, Delay::NoOpenShard);
    let lost = lab.pilot.home.dispatch_trial(&second.poll).unwrap();
    assert_eq!(
        lost.decision.answer.body.outcome,
        hearth_client::managed::Outcome::Waiting
    );
    assert!(lost.decision.award.is_none());
    first.release(&mut lab, &grant);
    lab.restart();
    assert_eq!(lab.distribution().open, 1);
    {
        let h = second.host.holder();
        let mut b = second.host.open();
        let r = *second.claim.reservation();
        let intent = second.claim.intent();
        let exit = Exit {
            target: b.target(&r).unwrap(),
            ending: Ending::NeverStarted,
            proof: [71; 32],
        };
        let node = &mut lab.pilot.nodes[1];
        node.local = second.host.local.clone();
        let mut source = evidence::custodian(node, exit);
        assert!(b.record_exit(&r, &source).is_err());
        assert_eq!(
            b.recover_dispatch(h, intent, &lab.pilot.home, &key(12))
                .unwrap(),
            Some(lost)
        );
        assert_eq!(b.outstanding().unwrap(), Some(r));
        b.record_exit(&r, &source).unwrap();
        let receipt = b.hand_back(&r, &mut source).unwrap();
        let mut s = b.schedule(h).unwrap();
        assert!(s.close_unassigned(intent, &receipt).is_err());
        s.acknowledge(r, receipt).unwrap();
        s.close_unassigned(intent, &receipt).unwrap();
        s.close_unassigned(intent, &receipt).unwrap();
        assert!(second.host.open().pending_intent(h).unwrap().is_none());
    }
    assert_eq!((lab.page().counts.open, lab.page().counts.held), (1, 0));
    let fresh = Reserved::resume(&lab, 1, second.host, 2);
    let renewed = fresh.answer(&lab);
    assert_eq!(renewed.decision.award.as_ref().unwrap().task.shard, 0);
    fresh.release(&mut lab, &renewed);
    assert_eq!(lab.distribution().outstanding, 0);
}

pub(in super::super) async fn observe_admitted(
    pilot: Pilot,
    doc: Admission,
    receipt: Signed<Approval>,
    read: fn(&std::path::Path, &str, &str, u32),
) {
    let mut lab = Lab {
        pilot,
        doc,
        receipt,
    };
    let console = tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let owner = &lab.doc.intent().owner;
    terminal::desk(console.path(), &owner.guild.key, &format!("http://{addr}"));
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(lab.pilot.home.clone(), listener, async {
        let _ = done.await;
    }));
    let check = |lab: &Lab, name: &'static str, n: u32| {
        let observed = lab.page();
        assert_eq!(observed.counts.open, 4 - n);
        assert_eq!(observed.counts.held, n);
        assert_eq!(observed.counts.pending_audit, 0);
        let path = console.path().to_owned();
        let job = lab.doc.intent().job.clone();
        tokio::task::spawn_blocking(move || read(&path, &job, name, n))
    };
    check(&lab, "before", 0).await.unwrap();
    let first = Reserved::new(&lab, 0);
    let second = Reserved::new(&lab, 1);
    let one = first.answer(&lab);
    let two = second.answer(&lab);
    assert_eq!(lab.distribution().outstanding, 2);
    check(&lab, "both", 2).await.unwrap();
    first.release(&mut lab, &one);
    check(&lab, "one", 1).await.unwrap();
    second.release(&mut lab, &two);
    check(&lab, "returned", 0).await.unwrap();
    assert_eq!(lab.distribution().outstanding, 0);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
