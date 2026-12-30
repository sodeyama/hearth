use super::*;
use std::thread;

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
        let db = Connection::open(slot.path()).unwrap();
        db.execute_batch("CREATE TABLE ticket(
            id BLOB PRIMARY KEY, epoch INTEGER UNIQUE, terms TEXT NOT NULL, binding TEXT,
            cancelled INTEGER, proof TEXT, returned INTEGER, CHECK(proof IS NULL OR binding IS NOT NULL)
        ) STRICT;
        CREATE UNIQUE INDEX only_active ON ticket((1)) WHERE returned IS NULL;").unwrap();
        slot
    }

    fn path(&self) -> PathBuf {
        self.root.join("isolated-scheduling.db")
    }

    fn open(&self) -> Option<Connection> {
        let db = Connection::open_with_flags(
            self.path(),
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .ok()?;
        db.busy_timeout(Duration::from_millis(50)).ok()?;
        Some(db)
    }

    fn grant(&self, r: Reservation) -> bool {
        let Some(db) = self.open() else { return false };
        let at = now();
        self.holder == r.holder
            && r.pool == self.pool
            && r.begins_ms <= at
            && r.ends_ms > at + BUDGET.get() as i64
            && db
                .execute(
                    "INSERT INTO ticket(id,epoch,terms)
                SELECT ?1,?2,?3 WHERE ?2>coalesce((SELECT max(epoch) FROM ticket),0)
                ON CONFLICT DO NOTHING",
                    params![r.ticket, r.epoch, encode(&r).unwrap()],
                )
                .is_ok_and(|n| n == 1)
    }

    fn cancel(&self, r: Reservation) -> bool {
        let Some(db) = self.open() else { return false };
        r.holder == self.holder
            && self.pool == r.pool
            && db
                .execute(
                    "UPDATE ticket SET cancelled=?1 WHERE terms=?2
            AND cancelled IS NULL AND returned IS NULL",
                    params![now(), encode(&r).unwrap()],
                )
                .is_ok_and(|n| n == 1)
    }

    pub(super) fn bind(&self, t: Target) {
        assert!(t.attempt.is_some() && t.unit.is_some());
        let r = t.reservation;
        assert_eq!(self.live(r.ticket).unwrap().0, r);
        let n = self
            .open()
            .unwrap()
            .execute(
                "UPDATE ticket SET binding=?1 WHERE terms=?2
           AND binding IS NULL AND cancelled IS NULL AND returned IS NULL",
                params![encode(&t).unwrap(), encode(&r).unwrap()],
            )
            .unwrap();
        assert_eq!(n, 1);
    }

    fn acknowledge(&self, book: &Book, r: Reservation, receipt: Receipt) -> bool {
        if r.holder != self.holder
            || r.pool != self.pool
            || receipt.exit.target.reservation != r
            || receipt.exit.ending != Ending::Reaped
            || receipt.confirmation == [0; 32]
        {
            return false;
        }
        let recorded = book.db.query_row(
            "SELECT returned FROM holds WHERE terms=?1 AND exit=?2 AND returned IS NOT NULL",
            params![encode(&r).unwrap(), encode(&receipt.exit).unwrap()],
            |row| row.get::<_, String>(0),
        );
        let proof = encode(&receipt).unwrap();
        if !recorded.is_ok_and(|v| v == proof) {
            return false;
        }
        self.open().unwrap().execute("UPDATE ticket SET proof=?1,returned=?2 WHERE terms=?3 AND binding=?4 AND returned IS NULL",
            params![proof,now(),encode(&r).unwrap(),encode(&receipt.exit.target).unwrap()]).is_ok_and(|n|n==1)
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
        let record = self
            .open()?
            .query_row(
                "SELECT terms FROM ticket WHERE id=?1 AND cancelled IS NULL AND returned IS NULL",
                [&ticket],
                |row| row.get::<_, String>(0),
            )
            .ok()?;
        let r: Reservation = decode(&record).ok()?;
        let at = now();
        (r.holder == self.holder
            && r.pool == self.pool
            && r.ticket == ticket
            && (r.begins_ms..r.ends_ms).contains(&at))
        .then(|| {
            (
                r,
                Sample {
                    unix_ms: at,
                    monotonic_ms: (at - r.begins_ms) as u64,
                    error_ms: 0,
                    wake_generation: 1,
                },
            )
        })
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
        let row=self.slot.open()?.query_row(
            "SELECT terms,binding FROM ticket WHERE cancelled IS NULL AND returned IS NULL AND binding IS NOT NULL",
            [],|q|Ok((q.get::<_,String>(0)?,q.get::<_,String>(1)?))).ok()?;
        let target: Target = decode(&row.1).ok()?;
        let r = target.reservation;
        (r.holder == self.slot.holder && r.pool == self.slot.pool && encode(&r).ok()? == row.0)
            .then_some((target, read.sample))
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
