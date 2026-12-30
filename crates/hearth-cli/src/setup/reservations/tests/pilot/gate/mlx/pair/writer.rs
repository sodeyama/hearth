use super::super::{
    fixed::{self, Mode, Return, Rig},
    journal::Journal,
};
use super::*;
use crate::setup::reservations::managed::{Authority, Sealed};

struct Home<'a> {
    run: OwnerRun<'a>,
    proof: &'a Registration,
    turn: Cell<u32>,
    fresh: std::cell::RefCell<Option<(Registered, i64, std::time::Instant)>>,
    armed: Cell<Option<std::time::Instant>>,
}

impl Sealed for Home<'_> {}
impl Home<'_> {
    fn ask(&self, run: &OwnerRun<'_>, step: Step) -> String {
        assert_eq!(self.run.request, run.request);
        assert_eq!(self.run.reply, run.reply);
        assert_eq!(self.run.plan, run.plan);
        assert_eq!(self.run.policy, run.policy);
        let grant = run.reply.award.as_ref().unwrap().grant.body.reference();
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        transmit(&Query {
            step,
            grant: grant.clone(),
            turn,
        });
        grant
    }
}
impl fixed::Refresh for Home<'_> {
    fn refresh(&self) {
        assert!(self.armed.get().is_none() && self.fresh.borrow().is_none());
        let start = std::time::Instant::now();
        let grant = self.ask(&self.run, Step::Admit);
        let (echo, device, enrolled): (String, Registered, i64) = receive();
        assert_eq!(echo, grant);
        self.fresh.replace(Some((device, enrolled, start)));
    }
}
impl Authority for Home<'_> {
    fn current(&self, run: OwnerRun<'_>, registration: &Registration) -> Result<(Registered, i64)> {
        assert_eq!(registration, self.proof);
        if self.turn.get() < 2 {
            let grant = self.ask(&run, Step::Current);
            let (echo, device, enrolled): (String, Registered, i64) = receive();
            assert_eq!(echo, grant);
            return Ok((device, enrolled));
        }
        assert_eq!(self.run.request, run.request);
        assert_eq!(self.run.reply, run.reply);
        assert_eq!(self.run.plan, run.plan);
        assert_eq!(self.run.policy, run.policy);
        let (device, enrolled, start) = self.fresh.take().ok_or(Fault::Unavailable)?;
        self.armed.set(Some(start));
        Ok((device, enrolled))
    }
    fn authorize<T>(&self, run: OwnerRun<'_>, action: impl FnOnce() -> Result<T>) -> Result<T> {
        let start = self.armed.take().ok_or(Fault::Unavailable)?;
        if self.run.request != run.request
            || self.run.reply != run.reply
            || self.run.plan != run.plan
            || self.run.policy != run.policy
            || start.elapsed() >= Duration::from_millis(250)
        {
            return Err(Fault::Unavailable);
        }
        action()
    }
}

fn remote(s: Setup, dir: &Path) -> (OwnerPlan, Node) {
    let host = &s.policy.host;
    assert_eq!(host.owner.key, key(2).public_key());
    assert_eq!(host.device.execution, key(12).public_key());
    assert_eq!(host.enforcer, key(22).public_key());
    assert_eq!(host.device.target.id, id(2));
    let physical = nvidia_pool();
    assert!(host.pool == hex::encode(physical));
    assert_eq!(s.policy.runtime, hearth_daemon::VllmRuntime::reference());
    assert_eq!(s.policy.memory_gib, 12);
    assert_eq!(s.plan.offers.len(), 2);
    let job = s.plan.verified().unwrap();
    assert!(s.policy.allows(&job, &s.plan.order.body, &s.plan.offers[1]));
    let digest = dataset(dir);
    let w = job.workload();
    assert_eq!(w.model_uri, MODEL);
    assert_eq!(w.model_revision, VERSION);
    assert_eq!(job.shards(), 4);
    assert_eq!(digest, w.dataset_sha256);
    let data = fs::read(
        dir.join("datasets")
            .join(format!("{}.jsonl", w.dataset_sha256)),
    )
    .unwrap();
    assert_eq!(hearth_client::auth::sha256_hex(&data), w.dataset_sha256);
    let pool = Pool {
        physical,
        enforcer: hex::decode(&host.enforcer[8..])
            .unwrap()
            .try_into()
            .unwrap(),
        ..POOL
    };
    let local = Local {
        root: dir.join("pool"),
        authority: Some(pool),
        observed: None,
        at: Sample {
            unix_ms: now(),
            monotonic_ms: 0,
            error_ms: 0,
            wake_generation: 1,
        },
    };
    Book::provision(&local).unwrap();
    (
        s.plan,
        Node {
            n: 2,
            proof: s.proof,
            enrolled: s.enrolled,
            consent: s.policy,
            local,
        },
    )
}

#[tokio::test]
#[ignore = "requires an authenticated private link to the paired owner trial and the fixed NVIDIA writer"]
async fn paired_fixed_writer() {
    isolated();
    let case = scenario();
    let data = tempdir().unwrap();
    let (plan, mut node) = remote(receive(), data.path());
    let rig = Rig::open(data.path());
    for (seq, shard) in [(1, 0), (2, 2)] {
        let (mut book, hold, request) = node.reserve_for(&plan, seq);
        transmit(&request);
        let reply: Disposition = receive();
        let issued = reply.award.as_ref().unwrap().permit.body.issued;
        let skew = issued - now();
        assert!(skew <= 500);
        if skew > 0 {
            tokio::time::sleep(Duration::from_millis(skew as u64 + 1)).await;
        }
        node.confirm(&plan, &request, &reply);
        let award = reply.award.as_ref().unwrap();
        assert_eq!((award.task.shard, award.grant.body.attempt), (shard, 1));
        let pin = || OwnerRun {
            plan: &plan,
            policy: &node.consent,
            request: &request,
            reply: &reply,
        };
        let home = Home {
            run: pin(),
            proof: &node.proof,
            turn: Cell::new(0),
            fresh: Default::default(),
            armed: Default::default(),
        };
        let source = Assignment {
            home: &home,
            plan: &plan,
            request: &request,
            reply: &reply,
        };
        let mut log = Journal::new(&node, award);
        let active = fixed::arm(&rig, &node, &mut book, hold, source, false).await;
        let admitted = active.admitted;
        let report: Option<StartReport> = admitted.then(|| log.begin());
        transmit(&report);
        let (grant, stop): (String, bool) = receive();
        assert_eq!(grant, award.grant.body.reference());
        let mode = match case {
            _ if !admitted => Mode::Closed,
            _ if stop => Mode::Linked,
            Case::Invalid => Mode::Invalid,
            Case::Missing => Mode::Missing,
            _ => Mode::Complete,
        };
        let collected = fixed::collect(&rig, pin(), book, log, active, mode).await;
        let expected = match collected.result {
            Return::Delivered(p) => {
                assert!(!stop);
                transmit(&Finish::Completed(Box::new(Submitted {
                    proof: p.proof.clone(),
                    bytes: p.output.bytes.clone(),
                    metrics: p.output.metrics.clone(),
                })));
                let ack: Signed<Accepted> = receive();
                let mut local = Book::open(&node.local).unwrap();
                assert!(local.acknowledge(&p, &ack).unwrap());
                assert!(local.awaiting_ack().unwrap().is_empty());
                assert!(local.outstanding().unwrap().is_none());
                case == Case::Normal && seq == 1
            }
            Return::Lost(l) => {
                transmit(&Finish::Interrupted(Box::new((l.handback, l.surrender))));
                assert_eq!(receive::<String>(), grant);
                let local = Book::open(&node.local).unwrap();
                assert!(local.outstanding().unwrap().is_none());
                assert!(local.awaiting_ack().unwrap().is_empty());
                l.expected && (seq == 2 || case != Case::Normal)
            }
        };
        collected
            .claim
            .clear(&mut Book::open(&node.local).unwrap())
            .unwrap();
        drop(collected.claim);
        transmit(&("returned", shard));
        assert_eq!(stop, seq == 2);
        assert_eq!(admitted, case != Case::Late);
        assert!(expected);
        if case != Case::Normal {
            break;
        }
    }
}
