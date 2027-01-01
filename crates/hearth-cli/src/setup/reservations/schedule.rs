use super::*;

const PREFIX: &str = "scheduled-v2:";

const TABLE: &str = "
CREATE TABLE bookings(
    ticket BLOB PRIMARY KEY, epoch INTEGER UNIQUE NOT NULL CHECK(epoch > 0),
    terms TEXT UNIQUE NOT NULL, shutdown_ms INTEGER NOT NULL CHECK(shutdown_ms > 0),
    issued TEXT NOT NULL,
    cancelled INTEGER NOT NULL DEFAULT 0 CHECK(cancelled IN (0,1)),
    retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1)),
    receipt TEXT UNIQUE,
    CHECK(retired = 0 OR cancelled = 1 OR receipt IS NOT NULL),
    CHECK(receipt IS NULL OR retired = 1)
) STRICT;
CREATE UNIQUE INDEX one_booking ON bookings((1)) WHERE retired = 0;";

pub(super) fn enabled(db: &Connection, pool: Pool) -> Result<bool> {
    let pin: String = db.query_row("SELECT pin FROM pool WHERE singleton=1", [], |r| r.get(0))?;
    let trial = pin.strip_prefix(intents::PREFIX);
    if trial.is_some() {
        intents::history(db)?;
    }
    let value = pin.strip_prefix(PREFIX).or(trial);
    if decode::<Pool>(value.unwrap_or(&pin))? != pool {
        return Err(Fault::Conflict);
    }
    if value.is_some() {
        if !matches!(pool.access, Access::Shared { .. }) {
            return Err(Fault::Conflict);
        }
        db.prepare(
            "SELECT ticket,epoch,terms,shutdown_ms,issued,cancelled,retired,receipt FROM bookings",
        )?;
    }
    Ok(value.is_some())
}

fn millis(margin: NonZeroU64) -> Result<i64> {
    i64::try_from(margin.get()).map_err(|_| Fault::Conflict)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub(super) issued: Sample,
    shutdown: NonZeroU64,
}

impl Stamp {
    fn read(r: &Reservation, text: &str, margin: i64) -> Result<Self> {
        let (unix_ms, monotonic_ms, error_ms, wake_generation) = decode(text)?;
        let issued = Sample {
            unix_ms,
            monotonic_ms,
            error_ms,
            wake_generation,
        };
        let shutdown = u64::try_from(margin)
            .ok()
            .and_then(NonZeroU64::new)
            .ok_or(Fault::InvalidResponse)?;
        if !r.current(issued, shutdown) {
            return Err(Fault::InvalidResponse);
        }
        Ok(Self { issued, shutdown })
    }

    pub(super) fn cutoff(self, r: &Reservation) -> Result<i64> {
        r.ends_ms
            .checked_sub(millis(self.shutdown)?)
            .ok_or(Fault::Conflict)
    }

    pub(super) fn permits_input(
        self,
        r: &Reservation,
        permit: hearth_core::execution::Permit,
        at: Sample,
    ) -> bool {
        self.permits(r, at)
            && i128::from(at.unix_ms) - i128::from(at.error_ms) >= i128::from(permit.issued_ms)
            && i128::from(at.unix_ms) + i128::from(at.error_ms) + i128::from(self.shutdown.get())
                < i128::from(permit.expires_ms)
    }

    pub(super) fn permits(self, r: &Reservation, at: Sample) -> bool {
        at.follows(self.issued) && r.current(at, self.shutdown)
    }
}

pub(super) fn check(
    db: &Connection,
    r: &Reservation,
    margin: Option<NonZeroU64>,
) -> Result<Option<Stamp>> {
    if !enabled(db, r.pool)? {
        return Ok(None);
    }
    let (text, ms): (String, i64) = db
        .query_row(
            "SELECT issued,shutdown_ms FROM bookings WHERE ticket=?1 AND epoch=?2 AND terms=?3
         AND cancelled=0 AND retired=0",
            params![&r.ticket, r.epoch, encode(r)?],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(Fault::Conflict)?;
    let stamp = Stamp::read(r, &text, ms)?;
    if margin.is_some_and(|limit| limit < stamp.shutdown) {
        return Err(Fault::Conflict);
    }
    Ok(Some(stamp))
}

pub(super) fn insert_booking(
    db: &Connection,
    r: Reservation,
    at: Sample,
    shutdown: NonZeroU64,
) -> Result<()> {
    let stamp = encode(&(at.unix_ms, at.monotonic_ms, at.error_ms, at.wake_generation))?;
    if !r.current(at, shutdown)
        || db.execute(
            "INSERT INTO bookings(ticket,epoch,terms,shutdown_ms,issued)
             SELECT ?1,?2,?3,?4,?5 WHERE ?2>coalesce((SELECT max(epoch) FROM bookings),0)
             AND NOT EXISTS(SELECT 1 FROM holds WHERE returned IS NULL)
             ON CONFLICT DO NOTHING",
            params![&r.ticket, r.epoch, encode(&r)?, millis(shutdown)?, stamp],
        )? != 1
    {
        return Err(Fault::Conflict);
    }
    Ok(())
}

impl Book {
    pub fn install_schedule(&mut self) -> Result<()> {
        self.install_mode(false)
    }

    pub fn install_trial_schedule(&mut self) -> Result<()> {
        self.install_mode(true)
    }

    fn install_mode(&mut self, trial: bool) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !matches!(self.pool.access, Access::Shared { .. })
            || enabled(&tx, self.pool)?
            || tx.prepare("SELECT 1 FROM holds")?.exists([])?
        {
            return Err(Fault::Conflict);
        }
        tx.execute_batch(TABLE)?;
        let prefix = if trial {
            tx.execute_batch(intents::TABLE)?;
            intents::history(&tx)?;
            intents::PREFIX
        } else {
            PREFIX
        };
        let changed = tx.execute(
            "UPDATE pool SET pin=?1 WHERE singleton=1",
            [format!("{prefix}{}", encode(&self.pool)?)],
        )?;
        if changed != 1 {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn schedule(&mut self, holder: Holder) -> Result<Schedule<'_>> {
        if !enabled(&self.db, self.pool)? {
            return Err(Fault::Unavailable);
        }
        Ok(Schedule { book: self, holder })
    }
}

pub struct Schedule<'a> {
    book: &'a mut Book,
    holder: Holder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Booking {
    pub target: Target,
    pub claimed: bool,
    pub cancelled: bool,
    pub exit_recorded: bool,
    pub return_recorded: bool,
    stamp: Stamp,
}

impl Schedule<'_> {
    pub fn outstanding(&self) -> Result<Option<Booking>> {
        let db = &self.book.db;
        if !enabled(db, self.book.pool)? {
            return Err(Fault::Unavailable);
        }
        let mut q = db.prepare(
            "SELECT b.terms,b.ticket,b.epoch,b.shutdown_ms,b.cancelled,
                    h.terms,h.attempt,h.unit,h.exit IS NOT NULL,h.returned IS NOT NULL,h.epoch,b.issued
             FROM bookings b LEFT JOIN holds h ON b.ticket=h.ticket
             WHERE b.retired=0",
        )?;
        let mut rows = q.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let raw = row.get::<_, String>(0)?;
        let r: Reservation = decode(&raw)?;
        let held: Option<String> = row.get(5)?;
        if r.pool != self.book.pool
            || r.ticket != row.get::<_, Id>(1)?
            || r.epoch != row.get::<_, i64>(2)?
            || encode(&r)? != raw
            || held.as_ref().is_some_and(|t| *t != raw)
            || held.as_ref().map(|_| r.epoch) != row.get::<_, Option<i64>>(10)?
        {
            return Err(Fault::InvalidResponse);
        }
        let target = Target {
            reservation: r,
            attempt: row.get(6)?,
            unit: row.get(7)?,
        };
        let item = Booking {
            target,
            claimed: held.is_some(),
            cancelled: row.get(4)?,
            exit_recorded: row.get(8)?,
            return_recorded: row.get(9)?,
            stamp: Stamp::read(&r, &row.get::<_, String>(11)?, row.get(3)?)?,
        };
        if rows.next()?.is_some() {
            return Err(Fault::Conflict);
        }
        Ok((r.holder == self.holder).then_some(item))
    }

    pub fn live(&self, at: Sample) -> Result<Target> {
        let b = self.outstanding()?.ok_or(Fault::Unavailable)?;
        if b.cancelled
            || b.exit_recorded
            || b.return_recorded
            || !b.stamp.permits(&b.target.reservation, at)
        {
            return Err(Fault::Unavailable);
        }
        Ok(b.target)
    }

    pub(super) fn write(&mut self, r: &Reservation) -> Result<rusqlite::Transaction<'_>> {
        if self.book.pool != r.pool || self.holder != r.holder {
            return Err(Fault::Conflict);
        }
        let tx = self
            .book
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !enabled(&tx, r.pool)? {
            return Err(Fault::Unavailable);
        }
        Ok(tx)
    }

    pub fn grant(&mut self, r: Reservation, at: Sample, shutdown: NonZeroU64) -> Result<()> {
        let tx = self.write(&r)?;
        if intents::mode(&tx)? {
            return Err(Fault::Conflict);
        }
        insert_booking(&tx, r, at, shutdown)?;
        tx.commit()?;
        Ok(())
    }

    pub fn cancel(&mut self, r: Reservation) -> Result<()> {
        let tx = self.write(&r)?;
        if tx.execute(
            "UPDATE bookings SET cancelled=1,
              retired=NOT EXISTS(SELECT 1 FROM holds WHERE ticket=?1)
             WHERE ticket=?1 AND epoch=?2 AND terms=?3 AND cancelled=0 AND retired=0",
            params![&r.ticket, r.epoch, encode(&r)?],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn acknowledge(&mut self, r: Reservation, receipt: Receipt) -> Result<()> {
        let tx = self.write(&r)?;
        let target = release::target(&tx, &r)?;
        if receipt.confirmation == [0; 32] || !release::exit_valid(&receipt.exit, &target) {
            return Err(Fault::Conflict);
        }
        if tx.execute(
            "UPDATE bookings SET receipt=?1,retired=1
             WHERE ticket=?2 AND terms=?3 AND epoch=?4 AND (retired=0 OR receipt=?1)
             AND EXISTS(SELECT 1 FROM holds WHERE ticket=?2 AND terms=?3 AND epoch=?4
                        AND exit=?5 AND returned=?1)",
            params![
                encode(&receipt)?,
                &r.ticket,
                encode(&r)?,
                r.epoch,
                encode(&receipt.exit)?
            ],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }
}
