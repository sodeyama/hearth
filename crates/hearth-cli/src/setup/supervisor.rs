use super::{
    error::{Fault, Result},
    roots,
    schema::Role,
    settings::Profile,
    store::{self, Store},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;

pub const LIVE: i64 = 10;
const STATE: &str = "
CREATE TABLE IF NOT EXISTS supervisors(
   name TEXT NOT NULL, role TEXT NOT NULL, instance TEXT NOT NULL,
   revision INTEGER NOT NULL, phase TEXT NOT NULL, observed INTEGER NOT NULL,
   stop INTEGER NOT NULL, PRIMARY KEY(name,role)
)";
pub struct Worker {
    root: std::path::PathBuf,
    installation: String,
    name: String,
    instance: String,
}

impl Worker {
    pub(super) fn open(&self) -> Result<Store> {
        let db = Store::open(&self.root, false)?;
        if db.root != self.root || db.installation != self.installation {
            return Err(Fault::Conflict);
        }
        active(&db.conn, &self.name, &self.instance)?;
        Ok(db)
    }
    pub(super) fn name(&self) -> &str {
        &self.name
    }
    pub(super) fn instance(&self) -> &str {
        &self.instance
    }
}

pub(super) fn active(db: &Connection, name: &str, instance: &str) -> Result<()> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM supervisors WHERE name=?1 AND role='worker'
        AND instance=?2 AND stop=0 AND phase IN ('starting','running'))",
        params![name, instance],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Fault::Conflict);
    }
    Ok(())
}

pub struct Lease {
    pub controller_key_digest: Option<String>,
    root: std::path::PathBuf,
    installation: String,
    _claim: Connection,
    db: Connection,
    instance: String,
    pub profile: Profile,
    pub revision: u32,
}

pub fn running(root: &Path, name: &str, role: Role) -> Result<bool> {
    if !store::name_ok(name) || role == Role::Console {
        return Err(Fault::Input("role"));
    }
    let path = root.join(format!("{name}.{}.lock", role.name()));
    if !path.try_exists()? {
        return Ok(false);
    }
    match lock(root, name, role) {
        Ok(_) => Ok(false),
        Err(Fault::Conflict) => Ok(true),
        Err(e) => Err(e),
    }
}

fn lock(root: &Path, name: &str, role: Role) -> Result<Connection> {
    if !store::name_ok(name) || role == Role::Console {
        return Err(Fault::Input("role"));
    }
    let path = root.join(format!("{name}.{}.lock", role.name()));
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(std::time::Duration::ZERO)?;
    conn.execute_batch("BEGIN EXCLUSIVE").map_err(|e| {
        if matches!(
            e.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ) {
            Fault::Conflict
        } else {
            Fault::Unavailable
        }
    })?;
    Ok(conn)
}

impl Lease {
    pub fn worker(&self, name: &str) -> Result<Worker> {
        active(&self.db, name, &self.instance)?;
        Ok(Worker {
            root: self.root.clone(),
            installation: self.installation.clone(),
            name: name.into(),
            instance: self.instance.clone(),
        })
    }

    pub fn acquire(
        storage: Store,
        name: &str,
        role: Role,
        expected: Option<u32>,
        now: i64,
    ) -> Result<Self> {
        Self::activated(storage, name, role, expected, || now, None)
    }
    pub fn activated(
        mut storage: Store,
        name: &str,
        role: Role,
        expected: Option<u32>,
        clock: impl FnOnce() -> i64,
        event: Option<super::registration::Activation<'_>>,
    ) -> Result<Self> {
        use super::registration::{self, Check, Record};
        let image = event
            .as_ref()
            .map(|_| registration::image(&storage.root))
            .transpose()?;
        let guard = lock(&storage.root, name, role)?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (revision, profile) = store::load(&tx, name, None)?;
        if !profile.roles.contains(&role) {
            return Err(Fault::Unavailable);
        }
        if expected.is_some_and(|v| v != revision) {
            return Err(Fault::Conflict);
        }
        roots::isolated(&tx, &storage.root, name, &profile)?;
        let profile = profile.resolved(&roots::base(&storage.root, name))?;
        let controller_key_digest = if role == Role::Controller {
            roots::controller_key(
                &profile.guild()?,
                profile.get("controller.device_control") == true,
            )?
        } else {
            None
        };
        let instance = store::id()?;
        let now = clock();
        if let Some(operation) = event {
            let last = status(&tx, name, role, now)?;
            let mut registered = Record::load(&tx, name, role)?;
            registered.activate(
                &operation,
                Check {
                    controller_key_digest: controller_key_digest.as_deref(),
                    now,
                    image: image.as_deref().ok_or(Fault::Unavailable)?,
                    revision,
                    autostart: profile.get(&format!("{}.autostart", role.name())) == true,
                    previous: last["instance"].as_str(),
                    stopped: last["phase"] == "stopped",
                    unconfirmed_stop: last["stop_requested"] == true && last["phase"] != "stopped",
                },
                &instance,
            )?;
            registered.save(&tx, name, role)?;
        }
        if role == Role::Worker {
            super::sharing::recover(&tx, name, now, &instance)?
        }
        tx.execute_batch(STATE)?;
        tx.execute(
            "INSERT OR REPLACE INTO supervisors(name,role,instance,revision,phase,observed,stop)
            VALUES(?1,?2,?3,?4,'starting',?5,0)",
            params![name, role.name(), instance, revision, now],
        )?;
        store::record(
            &tx,
            name,
            "owner",
            now,
            &format!("start_{}", role.name()),
            &instance,
        )?;
        tx.commit()?;
        Ok(Self {
            controller_key_digest,
            _claim: guard,
            root: storage.root,
            installation: storage.installation,
            db: storage.conn,
            instance,
            profile,
            revision,
        })
    }

    pub fn heartbeat(&self, now: i64) -> Result<bool> {
        let mut rows = self.db.prepare(
            "UPDATE supervisors SET observed=?1,
              phase=CASE WHEN stop<>0 THEN 'stopping' ELSE 'running' END
              WHERE instance=?2 AND phase IN ('starting','running','stopping') RETURNING stop",
        )?;
        rows.query_row(params![now, self.instance], |r| r.get(0))
            .map_err(|err| {
                if matches!(
                    err.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) {
                    Fault::Conflict
                } else {
                    Fault::Unavailable
                }
            })
    }

    pub fn finish(&self, clean: bool, now: i64) -> Result<()> {
        let phase = if clean { "stopped" } else { "failed" };
        if self.db.execute(
            "UPDATE supervisors SET phase=?1,observed=?2 WHERE instance=?3",
            params![phase, now, self.instance],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        Ok(())
    }
}

fn available(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='supervisors')",
        [],
        |r| r.get(0),
    )?)
}

pub fn status(db: &Connection, name: &str, role: Role, now: i64) -> Result<Value> {
    let (rev, profile) = store::load(db, name, None)?;
    if !profile.roles.contains(&role) || role == Role::Console {
        return Err(Fault::Unavailable);
    }
    let mut state = json!({"profile":name,"role":role,"revision":rev,"instance":null,
       "observed":null,"observed_revision":null,"age_secs":null,"restart_required":null,"stop_requested":null,"phase":"unknown","running":null,"intake":"off"});
    state["registration"] = super::registration::Record::load(db, name, role)?.summary(rev);
    if role == Role::Worker {
        state["slot"] = super::sharing::summary(db, name)?
    }
    if !available(db)? {
        return Ok(state);
    }
    let found = db
        .query_row(
            "SELECT instance,revision,phase,observed,stop FROM supervisors
        WHERE name=?1 AND role=?2",
            params![name, role.name()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?;
    if let Some((id, revision, phase, observed, stop)) = found {
        let fresh = (0..=LIVE).contains(&now.saturating_sub(observed));
        let stopped = matches!(phase.as_str(), "stopped" | "failed");
        state["instance"] = id.into();
        state["observed"] = observed.into();
        state["observed_revision"] = revision.into();
        state["age_secs"] = if now >= observed {
            now.saturating_sub(observed).into()
        } else {
            Value::Null
        };
        if stopped {
            state["restart_required"] = false.into()
        } else if fresh && phase == "running" {
            let changed = if rev != revision && role == Role::Controller {
                let (_, started) = store::load(db, name, Some(revision))?;
                super::schema::fields().into_iter().any(|f| {
                    f.activation == "controller_restart"
                        && f.key == f.setter
                        && started.get(f.key) != profile.get(f.key)
                })
            } else {
                false
            };
            state["restart_required"] = changed.into();
        }
        state["stop_requested"] = stop.into();
        state["running"] = if stopped {
            false.into()
        } else if fresh && phase == "running" {
            true.into()
        } else {
            Value::Null
        };
        state["phase"] = if fresh || stopped {
            phase.into()
        } else {
            "stale".into()
        };
    }
    Ok(state)
}

pub fn manual_stop(state: &mut Store, name: &str, role: Role, id: &str, now: i64) -> Result<Value> {
    local_stop(state, name, role, id, now, false)
}

pub fn emergency_stop(state: &mut Store, name: &str, id: &str, now: i64) -> Result<Value> {
    local_stop(state, name, Role::Worker, id, now, true)
}

fn local_stop(
    state: &mut Store,
    name: &str,
    role: Role,
    id: &str,
    now: i64,
    emergency: bool,
) -> Result<Value> {
    super::lifecycle::owner(state, name, now, |ctx| {
        let result = stop(ctx.db, name, role, id, now)?;
        if emergency {
            if result["running"] == false {
                return Err(Fault::Conflict);
            }
            super::sharing::stop(ctx, super::sharing::Mode::Now, &store::id()?)?;
        }
        let mut registration = super::registration::Record::load(ctx.db, name, role)?;
        if registration
            .launch
            .as_ref()
            .is_some_and(|l| l.previous.as_deref() == Some(id))
        {
            registration.launch = None;
            registration.save(ctx.db, name, role)?;
        }
        store::record(
            ctx.db,
            name,
            "owner",
            now,
            &format!("stop_{}", role.name()),
            id,
        )?;
        Ok(result)
    })
}

pub fn stop(db: &Connection, name: &str, role: Role, id: &str, now: i64) -> Result<Value> {
    let mut prior = status(db, name, role, now)?;
    if prior["instance"] != id {
        return Err(Fault::Conflict);
    }
    if prior["running"] == false {
        return Ok(prior);
    }
    let updated=db.execute("UPDATE supervisors SET stop=1 WHERE name=?1 AND role=?2 AND instance=?3 AND phase NOT IN ('stopped','failed')",
           params![name,role.name(),id])?;
    if updated == 0 {
        let latest = status(db, name, role, now)?;
        if latest["instance"] == id && latest["running"] == false {
            return Ok(latest);
        }
        return Err(Fault::Conflict);
    }
    prior["stop_requested"] = true.into();
    Ok(prior)
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::setup::{operation::Operation, plan::Change};
    use tempfile::tempdir;
    #[test]
    fn an_old_stop_cannot_reach_a_replacement_or_another_role() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("store");
        let mut state = Store::open(&root, true).unwrap();
        let plan = Operation::Plan {
            change: Change::Setup {
                roles: [Role::Controller, Role::Worker].into(),
                settings: [(
                    "controller.domain".into(),
                    serde_json::json!("test.example"),
                )]
                .into(),
            },
            expected: None,
        };
        let ticket = state.owner("lab", &plan, 0).unwrap();
        state
            .owner(
                "lab",
                &Operation::Apply {
                    ticket,
                    setup: true,
                },
                0,
            )
            .unwrap();
        let acquire =
            |role| Lease::acquire(Store::open(&root, false).unwrap(), "lab", role, None, 1);
        let control = acquire(Role::Controller).unwrap();
        let worker = acquire(Role::Worker).unwrap();
        assert!(running(&state.root, "lab", Role::Worker).unwrap());
        assert!(matches!(acquire(Role::Worker), Err(Fault::Conflict)));
        assert!(!worker.heartbeat(2).unwrap());
        let old = worker.instance.clone();
        let db = &state.conn;
        assert_eq!(status(db, "lab", Role::Worker, 2).unwrap()["running"], true);
        assert_eq!(
            status(db, "lab", Role::Worker, LIVE + 3).unwrap()["running"],
            Value::Null
        );
        stop(db, "lab", Role::Worker, &old, LIVE + 3).unwrap();
        assert!(worker.heartbeat(LIVE + 4).unwrap());
        assert!(!control.heartbeat(LIVE + 4).unwrap());
        worker.finish(true, LIVE + 5).unwrap();
        drop(worker);
        assert_eq!(
            status(db, "lab", Role::Worker, LIVE + 5).unwrap()["phase"],
            "stopped"
        );
        let new = acquire(Role::Worker).unwrap();
        assert_eq!(stop(db, "lab", Role::Worker, &old, 6), Err(Fault::Conflict));
        assert!(!new.heartbeat(7).unwrap());
    }
}
