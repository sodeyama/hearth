use super::*;
use crate::setup::reservations::intents::Claimed;
use hearth_client::managed::{
    Ending as Outcome, Surrender,
    trial::{Delay, Distribution, Estimate, TrialPoll, TrialReply},
    view::{Inspect, Page, Readout},
};
use hearth_daemon::VllmRuntime;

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
        let mut host = lab.host(index);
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

    fn release(self, lab: &mut Lab, reply: &TrialReply) {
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
        node.local = self.host.local;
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
