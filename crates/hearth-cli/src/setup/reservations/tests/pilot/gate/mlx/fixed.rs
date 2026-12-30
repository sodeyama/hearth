use super::journal::Journal;
use super::*;
use crate::setup::reservations::managed::Authority;
use hearth_client::{
    document::Signed,
    managed::{Delivery, Ending as End, Handback, Kind, OwnerRun, Surrender, WritingProof},
};
use hearth_core::execution::Observation;
use hearth_daemon::{
    ActiveContainer, PreparedContainer, TextRunner, VllmRuntime,
    custody::{LocalEngine, State as Status, Unit},
    watchdog::{BootWatch, Outcome, Reading, Timing},
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

mod booking;
const TIMING: Timing = Timing {
    interval: Duration::from_millis(10),
    confirm_within: Duration::from_secs(5),
};
const GIB: u32 = 12;
const MONITOR_MS: u64 = 800;

#[derive(Clone)]
struct Clock {
    outer: Option<Arc<outer::OuterWatch>>,
    boot: Arc<BootWatch>,
    start: Instant,
    first: Sample,
    lost: Arc<AtomicBool>,
}

impl Clock {
    fn read(&self) -> Reading {
        let mut reading = self.local();
        if reading.observation == Observation::Valid
            && let Some(watch) = &self.outer
            && !watch.current()
        {
            reading.observation = if watch.observed_inactive() {
                Observation::ReservationLost
            } else {
                Observation::ReservationUnknown
            };
        }
        reading
    }

    fn local(&self) -> Reading {
        let taken = Instant::now();
        let sample = Sample {
            unix_ms: self.first.unix_ms + taken.duration_since(self.start).as_millis() as i64,
            monotonic_ms: self.first.monotonic_ms
                + taken.duration_since(self.start).as_millis() as u64,
            ..self.first
        };
        let observation = if self.lost.load(Ordering::Acquire)
            || !self.boot.current()
            || now().abs_diff(sample.unix_ms) > 250
        {
            Observation::GuardLost
        } else {
            Observation::Valid
        };
        Reading {
            sample,
            observation,
            taken,
        }
    }
}

struct Fixed<'a> {
    backend: Backend<'a>,
    run: OwnerRun<'a>,
    prepared: Option<PreparedContainer>,
    scheduler: Option<&'a booking::Slot>,
    clock: Clock,
}

impl Enforcer for Fixed<'_> {
    fn host_directory(&self) -> &Path {
        self.backend.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.backend.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        let (reservation, _) = self.backend.live(ticket)?;
        if let Some(slot) = self.scheduler {
            let (seen, _) = slot.live(ticket)?;
            if reservation != seen {
                return None;
            }
        }
        let reading = self.clock.read();
        (ticket == reservation.ticket && reading.observation == Observation::Valid)
            .then_some((reservation, reading.sample))
    }
}

impl ManagedGuard for Fixed<'_> {
    type Running = ActiveContainer;
    fn open_view(&self) -> Option<View<'_>> {
        let v = self.backend.open_view()?;
        (v.available_gib >= GIB && v.installed == VllmRuntime::reference()).then_some(v)
    }
    fn start_fixed(
        &mut self,
        target: Target,
        window: Window,
        job: &ApprovedJob,
        task: &hearth_client::managed::Task,
    ) -> Result<ActiveContainer> {
        let a = self.run.reply.award.as_ref().ok_or(Fault::Unavailable)?;
        if &a.task != task
            || !job.covers(task)
            || target.attempt.map(hex::encode) != Some(a.grant.body.reference())
            || target.reservation.commitment() != a.grant.body.reservation
        {
            return Err(Fault::InvalidResponse);
        }
        let clock = self.clock.clone();
        let fixed = self.prepared.take().ok_or(Fault::Unavailable)?;
        let unit = target.unit.ok_or(Fault::Unavailable)?;
        let result = fixed
            .launch(&self.run, unit, window, TIMING, move || Some(clock.read()))
            .map_err(|_| Fault::Unavailable)?;
        self.backend.starts += 1;
        Ok(result)
    }
}

pub(super) struct Rig {
    boot: Arc<BootWatch>,
    scheduler: Option<booking::Slot>,
    engine: LocalEngine,
    runner: TextRunner<VllmRuntime>,
}

impl Rig {
    async fn pilot() -> Pilot {
        Pilot::with_selection(
            &[(VllmRuntime::reference(), GIB)],
            1,
            false,
            Some(nvidia_pool()),
            fixture,
        )
        .await
    }

    pub(super) fn open(root: &Path) -> Self {
        let data = PathBuf::from(std::env::var_os("HEARTH_WORKER_DATA").unwrap())
            .canonicalize()
            .unwrap();
        let runtime = VllmRuntime::new(&data, GIB);
        let models = data.join("models").canonicalize().unwrap();
        assert!(
            models
                .join("Qwen--Qwen2.5-0.5B-Instruct")
                .join(VERSION)
                .is_dir()
        );
        std::os::unix::fs::symlink(models, root.join("models")).unwrap();
        let input = InputStore::new(root.to_owned()).unwrap();
        let report = std::process::Command::new("/usr/bin/timeout")
            .args([
                "--kill-after=1s",
                "4s",
                "/usr/bin/nvidia-smi",
                "--query-gpu=uuid",
                "--format=csv,noheader",
            ])
            .env_clear()
            .output()
            .unwrap();
        assert!(report.status.success());
        let engine = LocalEngine::open_pinned(
            &PathBuf::from(std::env::var_os("HEARTH_TEST_DOCKER_SOCKET").unwrap()),
            nvidia_pool(),
            &report.stdout,
        )
        .unwrap();
        Self {
            boot: Arc::new(
                BootWatch::capture().expect("host boot and suspend observations required"),
            ),
            scheduler: None,
            engine,
            runner: TextRunner::new(runtime, input, u64::from(GIB) << 30),
        }
    }
}

pub(super) struct Active {
    claim: TrialClaim,
    pub(super) admitted: bool,
    _observer: Option<booking::Observer>,
    unit: Unit,
    execution: ActiveContainer,
    clock: Clock,
}

pub(super) trait Refresh: Authority {
    fn refresh(&self) {}
}
impl Refresh for Arc<Broker> {}

pub(super) async fn arm<H: Refresh>(
    rig: &Rig,
    node: &Node,
    book: &mut Book,
    held: Hold,
    source: Assignment<'_, H>,
    veto: bool,
) -> Active {
    let root = PathBuf::from(std::env::var_os("HEARTH_WORKER_DATA").unwrap());
    assert!(rig.boot.current());
    assert_eq!(held.reservation().pool.physical, nvidia_pool());
    let claim = book.claim_trial(&root.join("host-slots"), &held).unwrap();
    let mut first = node.local.at;
    if rig.scheduler.is_some() {
        first.wake_generation = rig.boot.generation();
        assert_eq!(held.first_sample().wake_generation, first.wake_generation);
    }
    let clock = Clock {
        outer: rig.scheduler.as_ref().and_then(|s| s.outer.clone()),
        boot: rig.boot.clone(),
        start: Instant::now(),
        first,
        lost: Arc::default(),
    };
    let status = Cell::new(State::Ready);
    let run = || OwnerRun {
        policy: &node.consent,
        plan: source.plan,
        request: source.request,
        reply: source.reply,
    };
    let mut guard = Fixed {
        backend: Backend {
            node,
            state: &status,
            starts: 0,
        },
        run: run(),
        clock: clock.clone(),
        prepared: None,
        scheduler: rig.scheduler.as_ref(),
    };
    let current = || Assignment {
        home: source.home,
        plan: source.plan,
        request: source.request,
        reply: source.reply,
    };
    let mut fetch = current().before_inputs(book, held, &mut guard).unwrap();
    let job = fetch.inputs();
    assert_eq!(job.workload().model_uri, MODEL);
    assert_eq!(job.workload().model_revision, VERSION);
    let (window, holder) = fetch.trial_inputs();
    let prepared = rig
        .runner
        .prepare_container(&rig.engine, &holder.run, window, TIMING, &mut || {
            Some(clock.read())
        })
        .await
        .unwrap();
    let unit = prepared.unit().clone();
    eprintln!("prepared fixed unit {}", unit.id());
    holder.prepared = Some(prepared);
    let mut inert = fetch.prepare(book, unit.fingerprint()).unwrap();
    let target = book.target(&node.local.observed.unwrap()).unwrap();
    assert_eq!(target.unit, Some(unit.fingerprint()));
    assert_eq!(rig.engine.state(&unit).await.unwrap(), Status::Created);
    let observer = rig.scheduler.as_ref().map(|slot| {
        slot.check_binding(target);
        let monitor = inert
            .monitor(
                book,
                slot.observe(clock.clone()),
                NonZeroU64::new(MONITOR_MS).unwrap(),
            )
            .unwrap();
        booking::Observer::spawn(monitor, slot)
    });
    source.home.refresh();
    let mut execution = inert.launch(book).unwrap();
    assert_eq!(guard.backend.starts, 1);
    let running = execution.running().await;
    if veto {
        status.set(State::Off);
    }
    source.home.refresh();
    let allowed = current().authorize_container(book, &guard, target, &mut execution);
    let admitted = running && allowed.is_ok() && execution.input_open().await;
    if !admitted {
        execution.control().interrupt();
    }
    Active {
        claim,
        _observer: observer,
        admitted,
        unit,
        execution,
        clock,
    }
}

pub(super) struct Loss {
    pub(super) handback: Signed<Handback>,
    pub(super) surrender: Signed<Surrender>,
    pub(super) expected: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    #[cfg(target_os = "linux")]
    Linked,
    Complete,
    Invalid,
    Missing,
    Lost,
    Monitored,
    Closed,
}

pub(super) enum Return {
    Delivered(Box<Pending>),
    Lost(Box<Loss>),
}

pub(super) struct Collected {
    pub(super) claim: TrialClaim,
    pub(super) result: Return,
    pub(super) first_exit_ms: i64,
    refusal: Option<(i64, i64)>,
    terminal: hearth_daemon::custody::Terminal,
    exit_observed: i64,
}

pub(super) async fn collect(
    rig: &Rig,
    run: OwnerRun<'_>,
    mut book: Book,
    mut log: Journal<'_>,
    active: Active,
    mode: Mode,
) -> Collected {
    let Active {
        claim,
        _observer,
        admitted,
        unit,
        execution,
        clock,
    } = active;
    let control = execution.control();
    let decision = async {
        #[cfg(target_os = "linux")]
        if mode == Mode::Linked {
            let received = tokio::task::spawn_blocking(super::pair::receive::<String>)
                .await
                .unwrap();
            assert_eq!(received, log.grant);
            clock.lost.store(true, Ordering::Release);
            return Some(Instant::now());
        }
        if mode == Mode::Lost {
            tokio::time::sleep(Duration::from_secs(3)).await;
            clock.lost.store(true, Ordering::Release);
            Some(Instant::now())
        } else {
            None
        }
    };
    let (report, at) = tokio::join!(execution.finish(), decision);
    drop(_observer);
    let outcome = report.outcome;
    eprintln!(
        "container {:?} loss to exit {:?}",
        outcome,
        at.and_then(|t| report.observed?.checked_duration_since(t))
    );
    assert!(!control.interrupt());
    let exit = report
        .exit
        .expect("unconfirmed exit must stay in quarantine");
    let exit_observed = chrono::DateTime::<chrono::Utc>::from(
        report
            .observed_wall
            .expect("the first engine exit observation must be timed"),
    )
    .timestamp_millis();
    rig.engine
        .check_gpu_after_exit(&unit, &exit)
        .await
        .expect("unconfirmed release must stay in quarantine");
    let reservation = book.outstanding().unwrap().unwrap();
    let target = book.target(&reservation).unwrap();
    assert_eq!(target.unit, Some(unit.fingerprint()));
    let first_observed = report
        .observed
        .expect("confirmed exits require an observation time");
    let refusal = control.reservation_stop().and_then(|stop| {
        let (taken, wall) = clock.outer.as_ref()?.inactive_at()?;
        let reply = chrono::DateTime::<chrono::Utc>::from(wall).timestamp_millis();
        let decision = chrono::DateTime::<chrono::Utc>::from(stop.wall).timestamp_millis();
        (taken <= stop.sample
            && stop.sample <= stop.decision
            && stop.decision < first_observed
            && reply <= decision)
            .then_some((reply, decision))
    });
    let seen = clock.first.unix_ms
        + i64::try_from(first_observed.duration_since(clock.start).as_millis()).unwrap();
    let record = Exit {
        target,
        ending: Ending::Reaped,
        proof: exit.fingerprint(),
    };
    let node = log.node;
    let saved = unit.retain(node.local.host_directory(), exit).unwrap();
    assert!(book.awaiting_ack().unwrap().is_empty());
    rig.engine.remove(&unit, &saved).await.unwrap();
    saved.verify(&unit).unwrap();
    assert!(rig.engine.state(&unit).await.is_err());
    let grant = log.grant.clone();
    let a = run.reply.award.as_ref().unwrap();
    let job = run
        .reply
        .verify_own(run.plan, run.policy, run.request)
        .unwrap();
    let normal = saved.record().status()
        == Status::Exited {
            code: 0,
            oom: false,
        };
    let expected_stop = !matches!(mode, Mode::Complete | Mode::Invalid | Mode::Missing);
    let raw = report.result.ok();
    let missing = raw.is_none();
    let valid = admitted && raw.is_some() && normal && outcome == Outcome::Completed;
    let checked = raw.and_then(|mut raw| {
        if expected_stop || !valid || mode == Mode::Missing {
            return None;
        }
        if mode == Mode::Invalid {
            raw.bytes.clear();
        }
        let result = job.check_writing(&a.task, &raw, &[42.0 + f64::from(a.task.shard)])?;
        Some((raw, result))
    });
    let Some((raw, result)) = checked else {
        let handback = log.release_bound(&mut book, record, End::Interrupted, "", seen);
        let release = Surrender {
            grant,
            handback: handback.body.reference(),
            issued: now(),
        }
        .sign(&key(node.n + 10))
        .unwrap();
        book.verified_return(run.request, run.reply, &handback, now())
            .unwrap();
        eprintln!(
            "container admitted {admitted}, no output {missing}, confirmed {:?}",
            saved.record().status()
        );
        let expected = if expected_stop {
            let stopped = match saved.record().status() {
                Status::Exited {
                    code: 137,
                    oom: false,
                } => true,
                Status::Exited {
                    code: 66,
                    oom: false,
                } => mode == Mode::Closed && !admitted,
                _ => false,
            };
            outcome == Outcome::Interrupted && missing && stopped
        } else {
            mode != Mode::Complete && valid
        };
        return Collected {
            claim,
            first_exit_ms: seen,
            refusal,
            terminal: saved.record().clone(),
            exit_observed,
            result: Return::Lost(Box::new(Loss {
                expected,
                handback,
                surrender: release,
            })),
        };
    };
    let c = result.commitment();
    log.record(Kind::Finished, c.digest());
    let handback = log.release_bound(&mut book, record, End::Finished, c.digest(), now());
    log.record(Kind::Released, c.digest());
    let delivery = Delivery {
        grant: grant.clone(),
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
    let book = Book::open(&node.local).unwrap();
    let pending = book.pending_writing(&grant).unwrap().unwrap();
    assert_eq!(pending.proof, proof);
    assert_eq!(pending.output, raw);
    Collected {
        claim,
        first_exit_ms: seen,
        refusal,
        terminal: saved.record().clone(),
        exit_observed,
        result: Return::Delivered(Box::new(pending)),
    }
}

#[tokio::test]
#[ignore = "requires exclusive local access to the pinned vLLM image, GPU, model and Docker socket"]
async fn a_bound_container_only_returns_a_verified_complete_writing() {
    for mode in [
        Mode::Closed,
        Mode::Lost,
        Mode::Invalid,
        Mode::Missing,
        Mode::Complete,
    ] {
        let mut lab = Rig::pilot().await;
        let rig = Rig::open(&lab.home.config().data_dir);
        let node = &mut lab.nodes[0];
        let (mut book, held, r, d) = node.poll(&lab.home, &lab.plan, 1);
        let source = Assignment {
            home: &lab.home,
            plan: &lab.plan,
            request: &r,
            reply: &d,
        };
        let run = OwnerRun {
            plan: &lab.plan,
            policy: &node.consent,
            request: &r,
            reply: &d,
        };
        let mut log = Journal::new(node, d.award.as_ref().unwrap());
        let active = arm(&rig, node, &mut book, held, source, mode == Mode::Closed).await;
        let admitted = active.admitted;
        if admitted {
            log.start(&lab.home);
        } else {
            assert_eq!(log.entries.len(), 1);
            let db = Connection::open_with_flags(
                lab.home.config().data_dir.join("guild.db"),
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            let started: u32 = db
                .query_row("SELECT COUNT(*) FROM managed_starts", [], |r| r.get(0))
                .unwrap();
            assert_eq!(started, 0);
        }
        let cfg = lab.home.config().clone();
        drop(lab.home);
        let collected = collect(&rig, run, book, log, active, mode).await;
        let home = Broker::open(cfg).unwrap().with_device_control().unwrap();
        let mut book = Book::open(&node.local).unwrap();
        assert!(book.outstanding().unwrap().is_none());
        collected.claim.clear(&mut book).unwrap();
        match collected.result {
            Return::Lost(loss) => {
                let Loss {
                    handback: h,
                    surrender: s,
                    expected,
                } = *loss;
                assert!(h.body.result.is_empty());
                assert!(book.awaiting_ack().unwrap().is_empty());
                assert!(home.reconcile_own(&h, Some(&s)).unwrap());
                assert!(!home.reconcile_own(&h, Some(&s)).unwrap());
                assert_eq!(admitted, mode != Mode::Closed);
                assert!(expected);
            }
            Return::Delivered(p) => {
                assert!(mode == Mode::Complete);
                let ack = home.accept_writing(&p.proof, &p.output).await.unwrap();
                assert_eq!(home.accept_writing(&p.proof, &p.output).await.unwrap(), ack);
                assert!(book.acknowledge(&p, &ack).unwrap());
                assert!(book.awaiting_ack().unwrap().is_empty());
            }
        }
    }
}
