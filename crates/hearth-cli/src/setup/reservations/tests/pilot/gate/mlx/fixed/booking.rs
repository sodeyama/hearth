use super::*;
use std::thread;

mod process;
mod trial;

#[derive(Clone)]
pub(super) struct Slot {
    root: PathBuf,
    pool: Pool,
    holder: Holder,
    silent: Arc<AtomicBool>,
}

impl Slot {
    fn provision(node: &Node) -> Self {
        let slot = Self {
            root: node.local.root.clone(),
            pool: node.local.exclusive_pool().unwrap(),
            holder: Holder::from_host(&node.consent.host).unwrap(),
            silent: Arc::default(),
        };
        Book::open(&slot).unwrap().install_schedule().unwrap();
        slot
    }

    fn with<T>(&self, action: impl FnOnce(&mut Schedule<'_>) -> Result<T>) -> Result<T> {
        let mut book = Book::open(self)?;
        let mut schedule = book.schedule(self.holder)?;
        action(&mut schedule)
    }

    fn sample() -> Sample {
        Sample {
            unix_ms: now(),
            monotonic_ms: 0,
            error_ms: 0,
            wake_generation: 1,
        }
    }

    fn grant(&self, r: Reservation) -> bool {
        self.with(|s| s.grant(r, Self::sample(), BUDGET)).is_ok()
    }

    fn cancel(&self, r: Reservation) -> bool {
        self.with(|s| s.cancel(r)).is_ok()
    }

    pub(super) fn check_binding(&self, t: Target) {
        assert!(t.attempt.is_some() && t.unit.is_some());
        assert_eq!(self.with(|s| s.live(Self::sample())).unwrap(), t);
    }

    fn acknowledge(&self, r: Reservation, receipt: Receipt) -> bool {
        self.with(|s| s.acknowledge(r, receipt)).is_ok()
    }

    pub(super) fn observe(&self, clock: Clock) -> Reader {
        Reader {
            slot: self.clone(),
            clock,
        }
    }
}

impl Enforcer for Slot {
    fn host_directory(&self) -> &Path {
        &self.root
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        Some(self.pool)
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        let mut at = Self::sample();
        let r = self.with(|s| s.live(at)).ok()?.reservation;
        at.monotonic_ms = u64::try_from(at.unix_ms.checked_sub(r.begins_ms)?).ok()?;
        (r.ticket == ticket).then_some((r, at))
    }
}

pub(super) struct Reader {
    slot: Slot,
    clock: Clock,
}

impl Enforcer for Reader {
    fn host_directory(&self) -> &Path {
        self.slot.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.slot.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        self.slot.live(ticket)
    }
}

impl BoundSource for Reader {
    fn assigned(&self) -> Option<(Target, Sample)> {
        let read = self.clock.read();
        if read.observation != Observation::Valid {
            return None;
        }
        let target = self.slot.with(|s| s.live(read.sample)).ok()?;
        Some((target, read.sample))
    }
}

pub(super) struct Observer {
    stop: Arc<AtomicBool>,
    task: Option<thread::JoinHandle<()>>,
}

impl Observer {
    pub(super) fn spawn(mut monitor: ReservationMonitor<Reader>, slot: &Slot) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let exit = stop.clone();
        let silent = slot.silent.clone();
        let task = thread::spawn(move || {
            while !exit.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(60));
                if !silent.load(Ordering::Acquire) && monitor.refresh().is_err() {
                    break;
                }
            }
        });
        Self {
            stop,
            task: Some(task),
        }
    }
}
impl Drop for Observer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}
