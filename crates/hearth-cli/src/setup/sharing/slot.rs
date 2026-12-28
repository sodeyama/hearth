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

struct Exit {
    id: String,
    state: &'static str,
    at: i64,
}

pub struct Slot {
    completed: Option<Exit>,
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
            completed: None,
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
        if self.completed.is_some() {
            return self.flush();
        }
        let Some(child) = self.child.as_mut() else {
            return self.claim(clock);
        };
        let lock = current(&self.store.conn, &self.name)?.lock;
        if let Some(state) = child.poll(lock.is_some())? {
            self.completed = Some(Exit {
                id: child.id.clone(),
                state,
                at: clock(),
            });
            self.child = None;
            self.flush()?
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let Some(done) = &self.completed else {
            return Ok(());
        };
        let Some(tx) = writer(&mut self.store.conn)? else {
            return Ok(());
        };
        end(&tx, &self.name, &done.id, done.state, done.at)?;
        match tx.commit() {
            Ok(()) => self.completed = None,
            Err(err) if busy(&err) => (),
            Err(err) => return Err(err.into()),
        }
        Ok(())
    }
    pub fn shutdown(&mut self, at: i64) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            let state = child.poll(true)?.ok_or(Fault::Unavailable)?;
            self.completed = Some(Exit {
                id: child.id.clone(),
                state,
                at,
            });
        }
        let tx = self
            .store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE supervisors SET stop=1 WHERE name=?1 AND role='worker' AND instance=?2",
            params![self.name, self.instance],
        )?;
        if let Some(done) = &self.completed {
            end(&tx, &self.name, &done.id, done.state, done.at)?;
        }
        tx.execute(
            "UPDATE local_checks SET phase='unconfirmed',ended=?3
           WHERE name=?1 AND instance=?2 AND phase='starting'",
            params![self.name, self.instance, at],
        )?;

        tx.execute(
            "UPDATE local_checks SET phase='cancelled',ended=?3
           WHERE name=?1 AND instance=?2 AND phase='queued'",
            params![self.name, self.instance, at],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn busy(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseLocked | rusqlite::ErrorCode::DatabaseBusy)
    )
}

fn writer(db: &mut Connection) -> Result<Option<rusqlite::Transaction<'_>>> {
    match db.transaction_with_behavior(TransactionBehavior::Immediate) {
        Ok(tx) => Ok(Some(tx)),
        Err(err) if busy(&err) => Ok(None),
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
    fn exit_evidence_and_audit_record_commit_together() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("home");
        let store = Store::open(&root, true).unwrap();
        store.conn.execute_batch(super::super::STATE).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO local_checks(name,id,instance,revision,barrier,issued,phase)
               VALUES('worker','diag','held',1,0,1,'running')",
            )
            .unwrap();
        store.conn.busy_timeout(std::time::Duration::ZERO).unwrap();
        let mut slot = Slot {
            store,
            name: "worker".into(),
            instance: "held".into(),
            binary: None,
            child: None,
            completed: Some(Exit {
                id: "diag".into(),
                state: "passed",
                at: 8,
            }),
        };
        let mut other = Store::open(&root, false).unwrap();
        let tx = other
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        slot.flush().unwrap();
        assert!(slot.completed.is_some());
        tx.rollback().unwrap();
        let tx = other.conn.transaction().unwrap();
        let inspect = |db: &Connection| super::super::check(db, "worker", Some("diag")).unwrap();
        assert_eq!(inspect(&tx)["phase"], "running");
        slot.flush().unwrap();
        assert!(slot.completed.is_some());
        tx.rollback().unwrap();
        assert_eq!(inspect(&other.conn)["phase"], "running");
        slot.flush().unwrap();
        slot.flush().unwrap();
        assert!(slot.completed.is_none());
        assert_eq!(inspect(&other.conn)["phase"], "passed");
        assert_eq!(inspect(&other.conn)["ended"], 8);
        let rows: u32 = other
            .conn
            .query_row(
                "SELECT count(*) FROM audit WHERE action='sharing_check_end'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
    }
    #[test]
    fn activation_window_never_extends_on_clock_jump() {
        assert!(!within(4, 3));
        assert!(within(4, 4));
        assert!(within(4, 13));
        assert!(!within(4, 14));
        assert!(!within(i64::MIN, i64::MAX));
    }
}
