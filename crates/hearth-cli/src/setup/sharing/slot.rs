use super::{
    Request,
    child::{Binary, Validator},
    current,
};
use crate::setup::{
    error::{Fault, Result},
    store::{self, Store},
    supervisor::Worker,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

pub struct Slot {
    store: Store,
    name: String,
    instance: String,
    binary: Option<Binary>,
    child: Option<Validator>,
}

impl Slot {
    pub fn open(worker: &Worker) -> Result<Self> {
        let store = worker.open()?;
        let name = worker.name();
        let instance = worker.instance();
        Ok(Self {
            store,
            name: name.to_owned(),
            instance: instance.to_owned(),
            binary: Binary::current().ok(),
            child: None,
        })
    }

    fn claim(&mut self, clock: impl Fn() -> i64) -> Result<()> {
        let name = &self.name;
        let work = "SELECT id,revision,barrier,issued,phase FROM local_checks
                     WHERE name=?1 AND instance=?2 AND phase IN ('queued','starting')";
        if !self
            .store
            .conn
            .prepare_cached(work)?
            .exists(params![name, self.instance])?
        {
            return Ok(());
        }
        let Some(tx) = writer(&mut self.store.conn)? else {
            return Ok(());
        };
        let found = tx
            .query_row(work, params![name, self.instance], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .optional()?;
        let Some((id, revision, barrier, issued, phase)) = found else {
            return Ok(());
        };
        if phase == "queued" {
            tx.execute("UPDATE local_checks SET phase='starting' WHERE name=?1 AND id=?2 AND phase='queued'",params![name,id])?;
            tx.commit()?;
            return Ok(());
        }
        let request = Request {
            id: &id,
            revision,
            barrier,
            instance: &self.instance,
        };
        let now = clock();
        let permitted = within(issued, now) && request.permitted(&tx, name, now)? && {
            let launch = clock();
            launch >= now && within(issued, launch)
        };
        let launched = if permitted {
            self.binary
                .as_ref()
                .and_then(|binary| binary.start(&id, &self.store.root, name).ok())
        } else {
            None
        };

        if let Some(proc) = &launched {
            let changed = tx.execute(
                "UPDATE local_checks SET phase='running',pid=?3
                WHERE name=?1 AND id=?2 AND phase='starting'",
                params![name, id, proc.pid()],
            )?;
            if changed != 1 {
                return Err(Fault::Conflict);
            }
        } else {
            tx.execute(
                "UPDATE local_checks SET phase=?3,ended=?4 WHERE name=?1 AND id=?2",
                params![
                    name,
                    id,
                    if permitted {
                        "launch_failed"
                    } else {
                        "cancelled"
                    },
                    now
                ],
            )?;
        }
        tx.commit()?;
        self.child = launched;
        Ok(())
    }

    pub fn poll(&mut self, clock: impl Fn() -> i64) -> Result<()> {
        let Some(child) = self.child.as_mut() else {
            return self.claim(clock);
        };
        let lock = current(&self.store.conn, &self.name)?.lock;
        if let Some(state) = child.poll(lock.is_some())? {
            end(&self.store.conn, &self.name, &child.id, state, clock())?;
            self.child = None
        }
        Ok(())
    }

    pub fn shutdown(&mut self, at: i64) -> Result<()> {
        let tx = self
            .store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE supervisors SET stop=1 WHERE name=?1 AND role='worker' AND instance=?2",
            params![self.name, self.instance],
        )?;
        if let Some(mut child) = self.child.take() {
            let phase = child.poll(true)?.ok_or(Fault::Unavailable)?;
            end(&tx, &self.name, &child.id, phase, at)?;
        }
        tx.execute(
            "UPDATE local_checks SET phase='cancelled',ended=?3
           WHERE name=?1 AND instance=?2 AND phase='queued'",
            params![self.name, self.instance, at],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn writer(db: &mut Connection) -> Result<Option<rusqlite::Transaction<'_>>> {
    match db.transaction_with_behavior(TransactionBehavior::Immediate) {
        Ok(tx) => Ok(Some(tx)),
        Err(err)
            if matches!(
                err.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseLocked | rusqlite::ErrorCode::DatabaseBusy)
            ) =>
        {
            Ok(None)
        }
        Err(err) => Err(err.into()),
    }
}

fn within(issued: i64, now: i64) -> bool {
    (0..10).contains(&now.saturating_sub(issued))
}

fn end(db: &Connection, name: &str, id: &str, phase: &str, at: i64) -> Result<()> {
    let count = db.execute(
        "UPDATE local_checks SET phase=?3,ended=?4,reaped=1
         WHERE name=?1 AND id=?2 AND phase='running'",
        params![name, id, phase, at],
    )?;
    if count != 1 {
        return Err(Fault::Conflict);
    }
    store::record(db, name, "supervisor", at, "sharing_check_end", id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_window_never_extends_on_clock_jump() {
        assert!(!within(4, 3));
        assert!(within(4, 4));
        assert!(within(4, 13));
        assert!(!within(4, 14));
        assert!(!within(i64::MIN, i64::MAX));
    }
}
