use super::{
    error::{Fault, Result},
    store::{decode, encode, private_database},
};
use hearth_core::execution::Sample;
mod conditions;
pub use conditions::{Conditions, Selection, Thermal, WorkerCheck};
mod physical;
pub use physical::TrialClaim;
mod evidence;
mod notice;
pub mod outer;
pub use notice::StopTarget;
mod launch;
mod outbox;
pub use outbox::{DeliveryRetry, Pending};
mod daily;
pub mod managed;
mod release;
mod usage;
pub use usage::Usage;
pub mod intents;
mod schedule;
pub use schedule::{Booking, Schedule};
mod ticket;
pub use launch::{BoundSource, Claim, Guard, Prepared, ReservationMonitor};
pub use release::{Custodian, Ending, Exit, Receipt, Target};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{num::NonZeroU64, path::Path, time::Duration};

#[cfg(test)]
mod tests;

const SCHEMA: &str = "
CREATE TABLE pool(
 singleton INTEGER PRIMARY KEY CHECK(singleton = 1), pin TEXT NOT NULL
) STRICT;
CREATE TABLE accounting(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), observed INTEGER NOT NULL CHECK(observed>=0), day INTEGER,cap INTEGER CHECK(cap>=0),roster TEXT,CHECK((day IS NULL)=(cap IS NULL))
) STRICT;
INSERT INTO accounting VALUES(1,0,NULL,NULL,NULL);
CREATE TABLE holds(
 ticket BLOB PRIMARY KEY, epoch INTEGER NOT NULL UNIQUE CHECK(epoch>0),
 terms TEXT NOT NULL UNIQUE, attempt BLOB UNIQUE, unit BLOB UNIQUE,
 exit TEXT UNIQUE, returned TEXT UNIQUE,
 CHECK(unit IS NULL OR attempt IS NOT NULL),
 CHECK(returned IS NULL OR exit IS NOT NULL)
) STRICT;
CREATE UNIQUE INDEX one_hold ON holds((1)) WHERE returned IS NULL;";

pub type Fingerprint = [u8; 32];
pub type Id = [u8; 16];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Access {
    Dedicated,
    Shared { arbiter: Fingerprint },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Pool {
    pub physical: Fingerprint,
    pub enforcer: Fingerprint,
    pub access: Access,
}

impl Pool {
    fn valid(self) -> bool {
        self.physical != [0; 32]
            && self.enforcer != [0; 32]
            && !matches!(self.access,Access::Shared{arbiter} if arbiter==[0;32])
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Holder {
    pub owner: Fingerprint,
    pub device: Id,
    pub generation: u32,
    pub instance: Id,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    pub pool: Pool,
    pub holder: Holder,
    pub ticket: Id,
    pub epoch: i64,
    pub begins_ms: i64,
    pub ends_ms: i64,
}

impl Reservation {
    fn current(&self, at: Sample, shutdown: NonZeroU64) -> bool {
        let h = &self.holder;
        self.ticket != [0; 16]
            && self.epoch > 0
            && self.begins_ms > 0
            && h.owner != [0; 32]
            && h.device != [0; 16]
            && h.instance != [0; 16]
            && h.generation > 0
            && i128::from(self.begins_ms) <= i128::from(at.unix_ms) - i128::from(at.error_ms)
            && i128::from(at.unix_ms) + i128::from(at.error_ms) + i128::from(shutdown.get())
                < i128::from(self.ends_ms)
    }
}

pub trait Enforcer {
    fn host_directory(&self) -> &Path;
    fn exclusive_pool(&self) -> Option<Pool>;
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)>;
}

pub struct Book {
    db: Connection,
    pool: Pool,
    root: std::path::PathBuf,
}

pub struct Hold {
    reservation: Reservation,
    shutdown: NonZeroU64,
    first: Sample,
}

impl Book {
    pub fn provision(enforcer: &impl Enforcer) -> Result<()> {
        let dir = enforcer.host_directory();
        let pool = enforcer.exclusive_pool().ok_or(Fault::Unavailable)?;
        if !dir.is_absolute() || !pool.valid() {
            return Err(Fault::Unavailable);
        }
        let path = private_database(dir, "reservations.db", true)?;
        let mut db = connect(&path)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(SCHEMA)?;
        Self::open_outbox(&tx)?;
        tx.execute("INSERT INTO pool VALUES(1,?1)", [encode(&pool)?])?;
        tx.commit()?;
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    }

    pub fn open(enforcer: &impl Enforcer) -> Result<Self> {
        let dir = enforcer.host_directory();
        if !dir.is_absolute() {
            return Err(Fault::Unavailable);
        }
        let pool = enforcer
            .exclusive_pool()
            .filter(|p| p.valid())
            .ok_or(Fault::Unavailable)?;
        let db = connect(&private_database(dir, "reservations.db", false)?)?;
        schedule::enabled(&db, pool)?;
        Self::open_outbox(&db)?;
        Ok(Self {
            db,
            pool,
            root: dir.canonicalize()?,
        })
    }

    pub fn outstanding(&self) -> Result<Option<Reservation>> {
        let raw = self
            .db
            .query_row("SELECT terms FROM holds WHERE returned IS NULL", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        raw.map(|v| decode(&v)).transpose()
    }

    pub fn reserve(
        &mut self,
        holder: Holder,
        expected: Reservation,
        shutdown: NonZeroU64,
        enforcer: &impl Enforcer,
    ) -> Result<Hold> {
        self.reserve_for(holder, expected, shutdown, enforcer, None)
    }

    fn reserve_for(
        &mut self,
        holder: Holder,
        expected: Reservation,
        shutdown: NonZeroU64,
        enforcer: &impl Enforcer,
        trial: Option<(&intents::Intent, &WorkerCheck<'_>)>,
    ) -> Result<Hold> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if expected.pool != self.pool
            || expected.holder != holder
            || intents::mode(&tx)? != trial.is_some()
        {
            return Err(Fault::Conflict);
        }
        let issued = schedule::check(&tx, &expected, Some(shutdown))?;
        let first = observe(&self.root, &expected, shutdown, enforcer)?;
        if let Some((item, check)) = trial {
            if item.proposal().reservation != expected || item.proposal().shutdown_ms != shutdown {
                return Err(Fault::Conflict);
            }
            if let Err(error) = item.check_claim(&tx, check, first) {
                tx.commit()?;
                return Err(error);
            }
        }
        if issued.is_some_and(|at| !at.permits(&expected, first)) {
            return Err(Fault::Unavailable);
        }
        let changed = tx.execute(
            "INSERT INTO holds(ticket,epoch,terms)
            SELECT ?1,?2,?3 WHERE ?2>coalesce((SELECT max(epoch) FROM holds),0)
            AND NOT EXISTS(SELECT 1 FROM holds WHERE returned IS NULL)
            ON CONFLICT DO NOTHING",
            params![&expected.ticket, expected.epoch, encode(&expected)?],
        )?;
        if changed != 1 {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(Hold {
            reservation: expected,
            shutdown,
            first,
        })
    }
}

impl Hold {
    pub fn reservation(&self) -> &Reservation {
        &self.reservation
    }
    pub fn first_sample(&self) -> Sample {
        self.first
    }
    pub fn shutdown_ms(&self) -> NonZeroU64 {
        self.shutdown
    }
}

fn observe(
    root: &Path,
    expected: &Reservation,
    shutdown: NonZeroU64,
    enforcer: &impl Enforcer,
) -> Result<Sample> {
    if enforcer.exclusive_pool() != Some(expected.pool)
        || enforcer.host_directory().canonicalize()? != root
    {
        return Err(Fault::Unavailable);
    }
    let (actual, at) = enforcer.live(expected.ticket).ok_or(Fault::Unavailable)?;
    if actual != *expected || !actual.current(at, shutdown) {
        return Err(Fault::Conflict);
    }
    Ok(at)
}

fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;")?;
    Ok(db)
}
