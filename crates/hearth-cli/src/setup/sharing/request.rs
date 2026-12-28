use super::{check, check_id, current, decision, initialize, owner, status};
use crate::setup::{
    error::{Fault, Result},
    plan::Session,
    schema::Role,
    store, supervisor,
};
use rusqlite::{Connection, params};
use serde_json::Value;

pub struct Request<'a> {
    pub id: &'a str,
    pub instance: &'a str,
    pub revision: u32,
    pub barrier: u32,
}

impl Request<'_> {
    pub(super) fn permitted(&self, db: &Connection, name: &str, at: i64) -> Result<bool> {
        let supervisor = supervisor::status(db, name, Role::Worker, at)?;
        let state = current(db, name)?;
        let capable: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM check_consumers
            WHERE name=?1 AND instance=?2 AND protocol=1)",
            params![name, self.instance],
            |r| r.get(0),
        )?;
        Ok(capable
            && supervisor["running"] == true
            && supervisor["stop_requested"] == false
            && supervisor["instance"] == self.instance
            && supervisor["revision"] == self.revision
            && state.lock.is_none()
            && self.barrier == state.barrier)
    }

    pub fn submit(&self, ctx: &Session<'_>) -> Result<Value> {
        owner(ctx)?;
        let (db, name) = (ctx.db, ctx.name);
        initialize(db, name)?;
        check_id(self.id)?;
        if !hearth_core::names::is_lower_hex(self.instance, 32) {
            return Err(Fault::Input("instance"));
        }
        let prior = check(db, name, Some(self.id))?;
        if !prior.is_null() {
            if prior["instance"] != self.instance
                || prior["barrier"] != self.barrier
                || prior["revision"] != self.revision
            {
                return Err(Fault::Conflict);
            }
            return status(ctx, Some(self.id));
        }
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return Err(Fault::Unavailable);
        }
        if !decision(db, name, Some(self.id))?.is_null()
            || !self.permitted(db, name, ctx.now)?
            || !supervisor::running(ctx.root, name, Role::Worker)?
        {
            return Err(Fault::Conflict);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let _slot = super::child::claim(ctx.root, name)?;
        let inserted = db.execute(
            "INSERT OR IGNORE INTO local_checks(name,id,instance,revision,barrier,issued,phase)
                          VALUES(?1,?2,?3,?4,?5,?6,'queued')",
            params![
                name,
                self.id,
                self.instance,
                self.revision,
                self.barrier,
                ctx.now
            ],
        )?;
        if inserted != 1 {
            return Err(Fault::Conflict);
        }
        store::record(db, name, "owner", ctx.now, "sharing_check", self.id)?;
        status(ctx, Some(self.id))
    }
}

pub(in crate::setup) fn recover(
    db: &Connection,
    name: &str,
    at: i64,
    instance: &str,
) -> Result<()> {
    initialize(db, name)?;
    db.execute(
        "INSERT INTO check_consumers(name,instance,protocol) VALUES(?1,?2,1)
        ON CONFLICT(name) DO UPDATE SET instance=excluded.instance,protocol=1",
        params![name, instance],
    )?;
    db.execute(
        "UPDATE local_checks SET phase=CASE WHEN phase='queued' THEN 'cancelled'
         ELSE 'unconfirmed' END,ended=?2 WHERE name=?1 AND phase IN ('queued','starting','running')",
        params![name, at],
    )?;
    Ok(())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::setup::{
        lifecycle,
        settings::Profile,
        sharing::{Mode, stop, unlock},
        store::Store,
        supervisor::Lease,
    };
    use tempfile::tempdir;

    #[test]
    fn durable_vetoes_cancel_queued_checks_without_stopping_the_supervisor() {
        let d = tempdir().unwrap();
        let root = d.path().join("home");
        let mut db = Store::open(&root, true).unwrap();
        let mut p = Profile::default();
        p.roles.insert(Role::Worker);
        db.conn
            .execute(
                "INSERT INTO revisions VALUES ('w',1,?1)",
                [store::encode(&p).unwrap()],
            )
            .unwrap();
        let claim = |now| {
            Lease::acquire(
                Store::open(&root, false).unwrap(),
                "w",
                Role::Worker,
                None,
                now,
            )
            .unwrap()
        };
        let service = claim(1);
        assert!(!service.heartbeat(2).unwrap());
        let instance = supervisor::status(&db.conn, "w", Role::Worker, 2).unwrap()["instance"]
            .as_str()
            .unwrap()
            .to_string();
        let check_id = "a".repeat(32);
        let token = "b".repeat(32);
        let req = Request {
            id: &check_id,
            instance: &instance,
            revision: 1,
            barrier: 0,
        };
        db.conn
            .execute("UPDATE check_consumers SET protocol=0", [])
            .unwrap();
        let submit = |ctx: &Session<'_>| req.submit(ctx);
        assert_eq!(
            lifecycle::owner(&mut db, "w", 2, submit),
            Err(Fault::Conflict)
        );
        db.conn
            .execute("UPDATE check_consumers SET protocol=1", [])
            .unwrap();
        lifecycle::owner(&mut db, "w", 2, |ctx| {
            assert_eq!(req.submit(ctx)?["check"]["phase"], "queued");
            assert_eq!(req.submit(ctx)?["check"]["phase"], "queued");
            let other = Request { id: &token, ..req };
            assert_eq!(other.submit(ctx), Err(Fault::Conflict));
            let closed = stop(ctx, Mode::Now, &token)?;
            assert_eq!(closed["emergency_lock"], token);
            assert_eq!(req.submit(ctx)?["check"]["phase"], "cancelled");
            assert_eq!(stop(ctx, Mode::Now, &token)?, closed);
            assert_eq!(stop(ctx, Mode::Finish, &token), Err(Fault::Conflict));
            assert_eq!(stop(ctx, Mode::Intake, &check_id), Err(Fault::Conflict));
            assert_eq!(
                stop(ctx, Mode::Finish, &"e".repeat(32))?["emergency_lock"],
                token
            );
            assert_eq!(unlock(ctx, &check_id), Err(Fault::Conflict));
            Ok(())
        })
        .unwrap();
        assert!(!service.heartbeat(3).unwrap());
        drop(service);
        let lost = Request {
            id: &"d".repeat(32),
            barrier: 3,
            ..req
        };
        let discarded: Result<()> = lifecycle::owner(&mut db, "w", 3, |ctx| {
            unlock(ctx, &token)?;
            assert!(lost.permitted(ctx.db, "w", 3)?);
            assert_eq!(lost.submit(ctx), Err(Fault::Conflict));
            Err(Fault::Approval)
        });
        assert_eq!(discarded, Err(Fault::Approval));
        let next = claim(4);
        assert!(!next.heartbeat(5).unwrap());
        lifecycle::owner(&mut db, "w", 5, |ctx| {
            let status = status(ctx, None)?;
            assert_eq!(status["emergency_lock"], token);
            let fresh = Request {
                id: &"f".repeat(32),
                instance: status["instance"].as_str().unwrap(),
                revision: 1,
                barrier: 2,
            };
            assert_eq!(fresh.submit(ctx), Err(Fault::Conflict));
            let unlocked = unlock(ctx, &token)?;
            assert_eq!(unlocked["intake"], "off");
            assert_eq!(fresh.submit(ctx), Err(Fault::Conflict));
            let fresh = Request {
                barrier: 3,
                ..fresh
            };
            assert_eq!(
                Request {
                    instance: &instance,
                    ..fresh
                }
                .submit(ctx),
                Err(Fault::Conflict)
            );
            assert_eq!(fresh.submit(ctx)?["check"]["phase"], "queued");
            assert_eq!(stop(ctx, Mode::Now, &token)?["emergency_lock"], Value::Null);
            assert_eq!(unlock(ctx, &token), Err(Fault::Conflict));
            Ok(())
        })
        .unwrap();
    }
}
