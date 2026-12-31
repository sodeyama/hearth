use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Denied,
    Booked,
    Cancelled,
    Claimed,
    Released,
    Closed,
}

pub(super) fn state(db: &Connection, item: &Intent) -> Result<State> {
    let r = item.source.reservation;
    item.validate(r.holder, r.pool)?;
    if !mode(db)? || !schedule::enabled(db, r.pool)? {
        return Err(Fault::Unavailable);
    }
    let saved = db
        .query_row(
            "SELECT state,closed FROM trial_intents
        WHERE id=?1 AND ticket=?2 AND epoch=?3 AND terms=?4 AND proposal=?5",
            params![item.id, &r.ticket, r.epoch, encode(&r)?, encode(item)?],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?
        .ok_or(Fault::Conflict)?;
    match (saved.0.as_str(), saved.1) {
        ("pending", false) => Ok(State::Pending),
        ("denied", true) => Ok(State::Denied),
        ("booked", closed) => {
            let status=db.query_row("SELECT b.cancelled,b.retired,h.ticket IS NOT NULL,h.returned IS NOT NULL
                FROM bookings b LEFT JOIN holds h ON b.ticket=h.ticket WHERE b.ticket=?1 AND b.terms=?2 AND b.epoch=?3",
                params![&r.ticket,encode(&r)?,r.epoch],
                |row|Ok((row.get::<_,bool>(0)?,row.get::<_,bool>(1)?,
                         row.get::<_,bool>(2)?,row.get::<_,bool>(3)?)))?;
            match (closed, status) {
                (true, (true, true, false, false) | (_, true, true, true)) => Ok(State::Closed),
                (false, (true, true, false, false)) => Ok(State::Cancelled),
                (false, (_, true, true, true)) => Ok(State::Released),
                (false, (false, false, false, false)) => Ok(State::Booked),
                (false, (_, false, true, _)) => Ok(State::Claimed),
                _ => Err(Fault::InvalidResponse),
            }
        }
        _ => Err(Fault::InvalidResponse),
    }
}

impl Schedule<'_> {
    pub fn observe_intent(&mut self, item: &Intent) -> Result<State> {
        let tx = self.write(&item.source.reservation)?;
        let saved = state(&tx, item)?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn abort_intent(&mut self, item: &Intent) -> Result<()> {
        let tx = self.write(&item.source.reservation)?;
        match state(&tx, item)? {
            State::Denied => return Ok(()),
            State::Pending => {}
            _ => return Err(Fault::Conflict),
        }
        deny(&tx, item)?;
        tx.commit()?;
        Ok(())
    }

    pub fn grant_intent(&mut self, item: &Intent, check: &WorkerCheck<'_>) -> Result<()> {
        let p = &item.source;
        let tx = self.write(&p.reservation)?;
        if state(&tx, item)? != State::Pending {
            return Err(Fault::Conflict);
        }
        if let Err(e) = item.allowed(&tx, check) {
            deny(&tx, item)?;
            tx.commit()?;
            return Err(e);
        }
        schedule::insert_booking(&tx, p.reservation, check.at, p.shutdown_ms)?;
        if tx.execute(
            "UPDATE trial_intents SET state='booked'
            WHERE id=?1 AND state='pending' AND closed=0",
            [&item.id],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn close_unused(&mut self, item: &Intent) -> Result<()> {
        let r = item.source.reservation;
        let tx = self.write(&r)?;
        match state(&tx, item)? {
            State::Booked => {
                if tx.execute(
                    "UPDATE bookings SET cancelled=1,retired=1 WHERE ticket=?1 AND retired=0
                     AND NOT EXISTS(SELECT 1 FROM holds WHERE ticket=?1)",
                    [&r.ticket],
                )? != 1
                {
                    return Err(Fault::Conflict);
                }
            }
            State::Cancelled => {}
            State::Closed
                if !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM holds WHERE ticket=?1)",
                    [&r.ticket],
                    |row| row.get::<_, bool>(0),
                )? =>
            {
                return Ok(());
            }
            _ => return Err(Fault::Conflict),
        }
        if tx.execute(
            "UPDATE trial_intents SET closed=1 WHERE id=?1 AND state='booked' AND closed=0
             AND poll IS NULL",
            [&item.id],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }
}

fn deny(db: &Connection, item: &Intent) -> Result<()> {
    if db.execute("UPDATE trial_intents SET state='denied',closed=1 WHERE id=?1 AND state='pending' AND closed=0",
        [&item.id])?!=1{return Err(Fault::Conflict);}
    Ok(())
}
