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

    fn claim(&mut self, now: i64) -> Result<()> {
        let name = &self.name;
        let pending = "SELECT id,revision,barrier,issued FROM local_checks
                     WHERE name=?1 AND instance=?2 AND phase='queued'";
        if !self
            .store
            .conn
            .prepare_cached(pending)?
            .exists(params![name, self.instance])?
        {
            return Ok(());
        }
        let tx = self
            .store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found = tx
            .query_row(pending, params![name, self.instance], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .optional()?;
        let Some((id, revision, barrier, issued)) = found else {
            return Ok(());
        };
        let request = Request {
            id: &id,
            revision,
            barrier,
            instance: &self.instance,
        };
        let permitted =
            (0..10).contains(&now.saturating_sub(issued)) && request.permitted(&tx, name, now)?;
        let mut launched = None;
        if permitted && let Some(binary) = &self.binary {
            launched = binary.start(&id, &self.store.root, name).ok()
        }
        if let Some(proc) = &launched {
            let changed = tx.execute(
                "UPDATE local_checks SET phase='running',pid=?3
                WHERE name=?1 AND id=?2 AND phase='queued'",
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

    pub fn poll(&mut self, at: i64) -> Result<()> {
        let Some(child) = self.child.as_mut() else {
            return self.claim(at);
        };
        let lock = current(&self.store.conn, &self.name)?.lock;
        if let Some(state) = child.poll(lock.is_some())? {
            end(&self.store.conn, &self.name, &child.id, state, at)?;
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
