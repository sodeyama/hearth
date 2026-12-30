use super::*;
use std::thread;

mod observer;
mod process;
mod trial;

#[derive(Clone)]
pub(super) struct Slot {
    pub(super) outer: Option<Arc<outer::OuterWatch>>,
    boot: Option<Arc<BootWatch>>,
    root: PathBuf,
    pool: Pool,
    holder: Holder,
    silent: Arc<AtomicBool>,
}

impl Slot {
    fn provision(node: &Node, boot: Arc<BootWatch>) -> Self {
        let slot = Self {
            outer: None,
            boot: Some(boot),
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

    fn sample(&self, r: Reservation) -> Result<Sample> {
        if self.outer.as_ref().is_some_and(|watch| !watch.covers(r)) {
            return Err(Fault::Unavailable);
        }
        let wake_generation = match &self.boot {
            Some(watch) if watch.current() => watch.generation(),
            Some(_) => return Err(Fault::Unavailable),
            None => 1,
        };
        let unix_ms = now();
        let delta = unix_ms.checked_sub(r.begins_ms).ok_or(Fault::Unavailable)?;
        Ok(Sample {
            unix_ms,
            monotonic_ms: u64::try_from(delta).map_err(|_| Fault::Unavailable)?,
            error_ms: 0,
            wake_generation,
        })
    }

    fn grant(&self, r: Reservation) -> bool {
        self.with(|s| s.grant(r, self.sample(r)?, BUDGET)).is_ok()
    }

    fn cancel(&self, r: Reservation) -> bool {
        self.with(|s| s.cancel(r)).is_ok()
    }

    pub(super) fn check_binding(&self, t: Target) {
        assert!(t.attempt.is_some() && t.unit.is_some());
        assert_eq!(
            self.with(|s| s.live(self.sample(t.reservation)?)).unwrap(),
            t
        );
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
        self.with(|s| {
            let r = s
                .outstanding()?
                .ok_or(Fault::Unavailable)?
                .target
                .reservation;
            let at = self.sample(r)?;
            if r.ticket != ticket || s.live(at)?.reservation != r {
                return Err(Fault::Unavailable);
            }
            Ok((r, at))
        })
        .ok()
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
        let read = self.clock.local();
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
