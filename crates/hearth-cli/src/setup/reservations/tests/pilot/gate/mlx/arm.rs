use super::*;
use hearth_core::execution::Observation;
use hearth_daemon::{
    ActiveWrite, MlxGuard, PreparedWrite, TextRunner,
    watchdog::{Control, Reading, Timing},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};

const TIMING: Timing = Timing {
    interval: Duration::from_millis(10),
    confirm_within: Duration::from_secs(5),
};

#[derive(Clone)]
struct Clock {
    first: Sample,
    start: Instant,
    lost: Arc<AtomicBool>,
}

impl Clock {
    fn read(&self) -> Reading {
        let taken = Instant::now();
        let elapsed = taken.duration_since(self.start).as_millis() as u64;
        let sample = Sample {
            monotonic_ms: self.first.monotonic_ms + elapsed,
            unix_ms: self.first.unix_ms + elapsed as i64,
            ..self.first
        };
        let observation = if self.lost.load(Ordering::Acquire) {
            Observation::ReservationLost
        } else {
            Observation::Valid
        };
        Reading {
            sample,
            taken,
            observation,
        }
    }
}

struct Device<'a> {
    backend: Backend<'a>,
    award: &'a Award,
    clock: Clock,
    unit: Fingerprint,
    ready: mpsc::Sender<Control>,
    prepared: Option<PreparedWrite>,
}

impl Enforcer for Device<'_> {
    fn host_directory(&self) -> &Path {
        self.backend.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.backend.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        let (seen, _) = self.backend.live(ticket)?;
        let reading = self.clock.read();
        (ticket == seen.ticket && reading.observation == Observation::Valid)
            .then_some((seen, reading.sample))
    }
}

impl ManagedGuard for Device<'_> {
    type Running = ActiveWrite;
    fn open_view(&self) -> Option<View<'_>> {
        self.backend.open_view()
    }
    fn start_fixed(
        &mut self,
        target: Target,
        window: Window,
        job: &ApprovedJob,
        task: &hearth_client::managed::Task,
    ) -> Result<ActiveWrite> {
        if task != &self.award.task
            || target.unit != Some(self.unit)
            || target.attempt.map(hex::encode) != Some(self.award.grant.body.reference())
            || target.reservation.commitment() != self.award.grant.body.reservation
        {
            return Err(Fault::InvalidResponse);
        }
        let work = lease(job, self.award)?;
        let clock = self.clock.clone();
        let guard = MlxGuard {
            window,
            timing: TIMING,
            clock: move || Some(clock.read()),
            ready: self.ready.clone(),
        };
        let active = self
            .prepared
            .take()
            .unwrap()
            .launch(&work, guard)
            .map_err(|_| Fault::Unavailable)?;
        self.backend.starts += 1;
        Ok(active)
    }
}

pub(super) fn local_runner(lab: &Pilot) -> TextRunner<MlxRuntime> {
    let dir = PathBuf::from(std::env::var_os("HEARTH_WORKER_DATA").unwrap());
    let runtime = MlxRuntime::new(&dir);
    assert!(runtime.is_installed());
    let models = dir.join("models").canonicalize().unwrap();
    assert!(
        models
            .join("Qwen--Qwen2.5-0.5B-Instruct")
            .join(VERSION)
            .is_dir()
    );
    let root = &lab.home.config().data_dir;
    std::os::unix::fs::symlink(models, root.join("models")).unwrap();
    TextRunner::new(runtime, InputStore::new(root.clone()).unwrap(), 4 << 30)
}

mod flow;

pub(super) struct Running {
    pub(super) driver: ActiveWrite,
    control: Control,
    clock: Clock,
    pub(super) unit: Fingerprint,
}

pub(super) async fn launch(
    node: &Node,
    book: &mut Book,
    held: Hold,
    source: Assignment<'_, Arc<Broker>>,
    runner: &TextRunner<MlxRuntime>,
) -> Running {
    begin(node, book, held, source, runner, None).await.0
}

struct Subscription {
    stop: mpsc::Sender<()>,
    watch: std::thread::JoinHandle<(u32, ReservationMonitor<Observer>)>,
    changes: mpsc::Sender<Change>,
}

impl Subscription {
    fn start(mut feed: ReservationMonitor<Observer>, changes: mpsc::Sender<Change>) -> Self {
        let (stop, done) = mpsc::channel();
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
        Self {
            stop,
            watch,
            changes,
        }
    }

    fn finish(self) -> (u32, ReservationMonitor<Observer>, mpsc::Sender<Change>) {
        drop(self.stop);
        let (checks, feed) = self.watch.join().unwrap();
        (checks, feed, self.changes)
    }
}

async fn begin(
    node: &Node,
    book: &mut Book,
    held: Hold,
    source: Assignment<'_, Arc<Broker>>,
    runner: &TextRunner<MlxRuntime>,
    silence: Option<NonZeroU64>,
) -> (Running, Option<Subscription>) {
    let state = Cell::new(State::Ready);
    let (ready, updates) = mpsc::channel();
    let clock = Clock {
        first: node.local.at,
        start: Instant::now(),
        lost: Arc::default(),
    };
    let award = source.reply.award.as_ref().unwrap();
    let unit = hearth_client::auth::sha256_hex(award.grant.body.reference().as_bytes());
    let unit: Fingerprint = hex::decode(unit).unwrap().try_into().unwrap();
    let mut device = Device {
        backend: Backend {
            node,
            state: &state,
            starts: 0,
        },
        award,
        clock: clock.clone(),
        unit,
        ready,
        prepared: None,
    };
    let mut fetch = source.before_inputs(book, held, &mut device).unwrap();
    let work = lease(fetch.inputs(), award).unwrap();
    let (window, backend) = fetch.trial_inputs();
    backend.prepared = Some(
        runner
            .prepare_supervised_write(&work, window, TIMING, &mut || Some(clock.read()))
            .await
            .unwrap(),
    );
    assert!(updates.try_recv().is_err());
    let mut inert = fetch.prepare(book, unit).unwrap();
    let watching = silence.map(|gap| {
        let (control, changes) = mpsc::channel();
        let observer = Observer {
            local: node.local.clone(),
            target: book.target(&node.local.observed.unwrap()).unwrap(),
            clock: clock.clone(),
            changes,
        };
        let feed = inert.monitor(book, observer, gap).unwrap();
        Subscription::start(feed, control)
    });
    let driver = inert.launch(book).unwrap();
    assert_eq!(device.backend.starts, 1);
    let control = updates.try_recv().unwrap();
    (
        Running {
            driver,
            control,
            clock,
            unit,
        },
        watching,
    )
}

enum Change {
    Grant,
    Epoch,
    Stall(mpsc::Receiver<()>),
}

struct Observer {
    local: Local,
    target: Target,
    clock: Clock,
    changes: mpsc::Receiver<Change>,
}

impl Enforcer for Observer {
    fn host_directory(&self) -> &Path {
        self.local.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.local.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        self.local.live(ticket)
    }
}

impl BoundSource for Observer {
    fn assigned(&self) -> Option<(Target, Sample)> {
        let mut target = self.target;
        let at = self.clock.read().sample;
        match self.changes.try_recv() {
            Ok(Change::Grant) => target.attempt = Some([123; 32]),
            Ok(Change::Epoch) => target.reservation.epoch += 1,
            Ok(Change::Stall(wait)) => wait.recv_timeout(Duration::from_secs(8)).ok()?,
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        Some((target, at))
    }
}

#[tokio::test]
#[ignore = "requires the fixed local MLX installation and the pinned fixture weights"]
async fn a_local_guard_reaps_one_real_owner_writer_without_releasing_the_hold() {
    let mut lab = Pilot::with_manifest(1, false, fixture).await;
    let runner = local_runner(&lab);
    let node = &mut lab.nodes[0];
    let (mut book, held, request, reply) = node.poll(&lab.home, &lab.plan, 1);
    let reservation = *held.reservation();
    let work = Assignment {
        home: &lab.home,
        plan: &lab.plan,
        request: &request,
        reply: &reply,
    };
    let Running {
        driver,
        control,
        clock,
        unit,
    } = launch(node, &mut book, held, work, &runner).await;
    assert_eq!(book.target(&reservation).unwrap().unit, Some(unit));
    let decision = async {
        tokio::time::sleep(Duration::from_millis(350)).await;
        clock.lost.store(true, Ordering::Release);
        Instant::now()
    };
    let (run, at) = tokio::join!(driver.finish(), decision);
    assert_eq!(run.outcome, hearth_daemon::watchdog::Outcome::Interrupted);
    assert!(run.result.is_err());
    assert!(!control.interrupt());
    eprintln!("owner MLX run interrupted after {:?}", at.elapsed());
    drop(book);
    let book = Book::open(&node.local).unwrap();
    assert_eq!(book.outstanding().unwrap(), Some(reservation));
    assert!(book.awaiting_ack().unwrap().is_empty());
}
