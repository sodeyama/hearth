use super::{
    error::{Fault, Result},
    plan::Session,
    schema::Role,
    store, supervisor,
};
use hearth_core::names::is_lower_hex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod child;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod slot;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use slot::Slot;
mod request;
pub use request::Request;
pub(super) use request::recover;

const STATE: &str = "
CREATE TABLE IF NOT EXISTS local_stops(
 name TEXT NOT NULL, barrier INTEGER NOT NULL, id TEXT NOT NULL, mode TEXT NOT NULL,
 issued INTEGER NOT NULL, emergency TEXT, active TEXT,
 PRIMARY KEY(name,barrier), UNIQUE(name,id)) STRICT;
CREATE TABLE IF NOT EXISTS check_consumers(
 name TEXT PRIMARY KEY, instance TEXT NOT NULL, protocol INTEGER NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS local_checks(
 name TEXT NOT NULL, id TEXT NOT NULL, instance TEXT NOT NULL, revision INTEGER NOT NULL,
 barrier INTEGER NOT NULL, issued INTEGER NOT NULL, phase TEXT NOT NULL,
 pid INTEGER, ended INTEGER, reaped INTEGER, PRIMARY KEY(name,id)) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS one_check ON local_checks(name)
 WHERE phase IN ('queued','running');
CREATE UNIQUE INDEX IF NOT EXISTS one_launch ON local_checks(name)
 WHERE phase IN ('queued','starting','running');";

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Mode {
    Intake,
    Finish,
    Now,
}

#[derive(Default)]
struct Current {
    barrier: u32,
    id: Option<String>,
    lock: Option<String>,
}

fn current(db: &Connection, name: &str) -> Result<Current> {
    Ok(db
        .query_row(
            "SELECT barrier,id,emergency FROM local_stops
        WHERE name=?1 ORDER BY barrier DESC LIMIT 1",
            [name],
            |r| {
                Ok(Current {
                    barrier: r.get(0)?,
                    id: r.get(1)?,
                    lock: r.get(2)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

fn initialize(db: &Connection, name: &str) -> Result<()> {
    let (_, profile) = store::load(db, name, None)?;
    if !profile.roles.contains(&Role::Worker) {
        return Err(Fault::Unavailable);
    }
    db.execute_batch(STATE)?;
    Ok(())
}

fn check_id(id: &str) -> Result<()> {
    if !is_lower_hex(id, 32) {
        return Err(Fault::Input("request_id"));
    }
    Ok(())
}

fn append(db: &Connection, name: &str, id: &str, mode: &str, at: i64) -> Result<()> {
    check_id(id)?;
    initialize(db, name)?;
    let previous: Option<String> = db
        .query_row(
            "SELECT mode FROM local_stops WHERE name=?1 AND id=?2",
            params![name, id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(prior) = previous {
        return if prior == mode {
            Ok(())
        } else {
            Err(Fault::Conflict)
        };
    }
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_checks WHERE name=?1 AND id=?2)",
        params![name, id],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Fault::Conflict);
    }
    let old = current(db, name)?;
    let next = old.barrier.checked_add(1).ok_or(Fault::Conflict)?;
    let lock = match mode {
        "now" => Some(id),
        "unlock" => None,
        _ => old.lock.as_deref(),
    };
    let running: Option<String> = db
        .query_row(
            "SELECT id FROM (SELECT id,phase FROM local_checks WHERE name=?1 ORDER BY rowid DESC LIMIT 1)
         WHERE phase IN ('starting','running','unconfirmed')",
            [name],
            |r| r.get(0),
        )
        .optional()?;
    db.execute("INSERT INTO local_stops(name,barrier,id,mode,issued,emergency,active) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![name,next,id,mode,at,lock,running])?;
    db.execute(
        "UPDATE local_checks SET phase='cancelled',ended=?2 WHERE name=?1 AND phase='queued'",
        params![name, at],
    )?;
    let actor = if mode == "remote" { "device" } else { "owner" };
    store::record(db, name, actor, at, &format!("sharing_{mode}"), id)
}

pub(super) fn has_remote(db: &Connection, name: &str) -> Result<bool> {
    initialize(db, name)?;
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_stops WHERE name=?1 AND mode='remote')",
        [name],
        |row| row.get(0),
    )?)
}

pub(super) fn remote(db: &Connection, name: &str, at: i64) -> Result<()> {
    append(db, name, &store::id()?, "remote", at)
}

pub fn stop(ctx: &Session<'_>, mode: Mode, id: &str) -> Result<Value> {
    owner(ctx)?;
    append(
        ctx.db,
        ctx.name,
        id,
        match mode {
            Mode::Now => "now",
            Mode::Finish => "finish",
            Mode::Intake => "intake",
        },
        ctx.now,
    )?;
    status(ctx, Some(id))
}

pub fn unlock(ctx: &Session<'_>, token: &str) -> Result<Value> {
    owner(ctx)?;
    initialize(ctx.db, ctx.name)?;
    check_id(token)?;
    if current(ctx.db, ctx.name)?.lock.as_deref() != Some(token)
        || ctx.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM local_checks WHERE name=?1 AND phase IN ('starting','running'))",
            [ctx.name],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(Fault::Conflict);
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let _slot = child::claim(ctx.root, ctx.name)?;
    append(ctx.db, ctx.name, &store::id()?, "unlock", ctx.now)?;
    status(ctx, None)
}

fn owner(ctx: &Session<'_>) -> Result<()> {
    if ctx.actor != "owner" || ctx.scope.is_some() {
        return Err(Fault::Unavailable);
    }
    Ok(())
}

pub(super) fn summary(db: &Connection, name: &str) -> Result<Value> {
    let ready: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='local_stops')",
        [],
        |r| r.get(0),
    )?;
    if !ready {
        return Ok(json!({"barrier":0,"emergency_locked":false,"last_check":null}));
    }
    let state = current(db, name)?;
    let task = check(db, name, None)?;
    Ok(
        json!({"barrier":state.barrier,"emergency_locked":state.lock.is_some(),"last_check":task["phase"]}),
    )
}

fn decision(db: &Connection, name: &str, id: Option<&str>) -> Result<Value> {
    let Some(id) = id else { return Ok(Value::Null) };
    Ok(db.query_row("SELECT s.mode,s.barrier,s.issued,s.active,c.reaped,c.phase
        FROM local_stops s LEFT JOIN local_checks c ON c.name=s.name AND c.id=s.active
        WHERE s.name=?1 AND s.id=?2",params![name,id],|r|{
        let mode=r.get::<_,String>(0)?;
        let active:Option<String>=r.get(3)?;
        let reaped:Option<bool>=r.get(4)?;
        let state=match mode.as_str(){
            "unlock"=>"unlocked",
            "finish"|"now" if active.is_some()=>match (reaped,r.get::<_,Option<String>>(5)?.as_deref()){
                (Some(true),_)=>"exit_confirmed",
                (_,Some("running"|"starting"))=>"pending_exit",
                (_,Some("cancelled"|"launch_failed"))=>"intake_closed",
                _=>"exit_unconfirmed",
            },
            _=>"intake_closed",
        };
        Ok(json!({"id":id,"mode":mode,"barrier":r.get::<_,u32>(1)?,"issued":r.get::<_,i64>(2)?,
                 "active_check":active,"state":state,"check_reaped":reaped}))
    }).optional()?.unwrap_or(Value::Null))
}

fn check(db: &Connection, name: &str, id: Option<&str>) -> Result<Value> {
    Ok(db.query_row("SELECT id,instance,revision,barrier,issued,phase,pid,ended,reaped FROM local_checks
        WHERE name=?1 AND (?2 IS NULL OR id=?2) ORDER BY rowid DESC LIMIT 1",params![name,id],|r|{
        Ok(json!({"id":r.get::<_,String>(0)?,"instance":r.get::<_,String>(1)?,"revision":r.get::<_,u32>(2)?,
            "barrier":r.get::<_,u32>(3)?,"issued":r.get::<_,i64>(4)?,"phase":r.get::<_,String>(5)?,
            "pid":r.get::<_,Option<u32>>(6)?,"ended":r.get::<_,Option<i64>>(7)?,
            "reaped":r.get::<_,Option<bool>>(8)?}))
    }).optional()?.unwrap_or(Value::Null))
}

pub fn status(ctx: &Session<'_>, id: Option<&str>) -> Result<Value> {
    owner(ctx)?;
    if let Some(id) = id {
        check_id(id)?
    }
    let (db, name) = (ctx.db, ctx.name);
    initialize(db, name)?;
    let current = current(db, name)?;
    let service = supervisor::status(db, name, Role::Worker, ctx.now).unwrap_or(Value::Null);
    let decision = decision(db, name, id.or(current.id.as_deref()))?;
    let task = check(db, name, id)?;
    if id.is_some() && decision.is_null() && task.is_null() {
        return Err(Fault::Unavailable);
    }
    Ok(
        json!({"profile":name,"barrier":current.barrier,"emergency_lock":current.lock,"intake":"off",
        "stop":decision,"check":task,"revision":service["revision"],"instance":service["instance"],
        "supervisor":service["phase"],"running":service["running"],"age_secs":service["age_secs"]}),
    )
}
