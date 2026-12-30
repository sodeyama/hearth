use super::*;

const PREFIX: &str = "scheduled-v1:";

const TABLE: &str = "
CREATE TABLE bookings(
    ticket BLOB PRIMARY KEY, epoch INTEGER UNIQUE NOT NULL CHECK(epoch > 0),
    terms TEXT UNIQUE NOT NULL, shutdown_ms INTEGER NOT NULL CHECK(shutdown_ms > 0),
    cancelled INTEGER NOT NULL DEFAULT 0 CHECK(cancelled IN (0,1)),
    retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1)),
    receipt TEXT UNIQUE,
    CHECK(retired = 0 OR cancelled = 1 OR receipt IS NOT NULL),
    CHECK(receipt IS NULL OR retired = 1)
) STRICT;
CREATE UNIQUE INDEX one_booking ON bookings((1)) WHERE retired = 0;";

pub(super) fn enabled(db: &Connection, pool: Pool) -> Result<bool> {
    let pin: String = db.query_row("SELECT pin FROM pool WHERE singleton=1", [], |r| r.get(0))?;
    let value = pin.strip_prefix(PREFIX);
    if decode::<Pool>(value.unwrap_or(&pin))? != pool {
        return Err(Fault::Conflict);
    }
    if value.is_some() {
        if !matches!(pool.access, Access::Shared { .. }) {
            return Err(Fault::Conflict);
        }
        db.prepare(
            "SELECT ticket,epoch,terms,shutdown_ms,cancelled,retired,receipt FROM bookings",
        )?;
    }
    Ok(value.is_some())
}

fn millis(margin: NonZeroU64) -> Result<i64> {
    i64::try_from(margin.get()).map_err(|_| Fault::Conflict)
}

pub(super) fn check(db: &Connection, r: &Reservation, margin: Option<NonZeroU64>) -> Result<()> {
    if enabled(db, r.pool)?
        && !db
            .prepare(
                "SELECT 1 FROM bookings WHERE ticket=?1 AND epoch=?2 AND terms=?3
         AND cancelled=0 AND retired=0 AND (?4 IS NULL OR shutdown_ms<=?4)",
            )?
            .exists(params![
                &r.ticket,
                r.epoch,
                encode(r)?,
                margin.map(millis).transpose()?
            ])?
    {
        return Err(Fault::Conflict);
    }
    Ok(())
}

impl Book {
    pub fn install_schedule(&mut self) -> Result<()> {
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
        let changed = tx.execute(
            "UPDATE pool SET pin=?1 WHERE singleton=1",
            [format!("{PREFIX}{}", encode(&self.pool)?)],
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

impl Schedule<'_> {
    fn write(&mut self, r: &Reservation) -> Result<rusqlite::Transaction<'_>> {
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
        if !r.current(at, shutdown)
            || tx.execute(
                "INSERT INTO bookings(ticket,epoch,terms,shutdown_ms)
             SELECT ?1,?2,?3,?4 WHERE ?2>coalesce((SELECT max(epoch) FROM bookings),0)
             AND NOT EXISTS(SELECT 1 FROM holds WHERE returned IS NULL)
             ON CONFLICT DO NOTHING",
                params![&r.ticket, r.epoch, encode(&r)?, millis(shutdown)?],
            )? != 1
        {
            return Err(Fault::Conflict);
        }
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
