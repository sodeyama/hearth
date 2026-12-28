use super::{
    error::{Fault, Result},
    lifecycle,
    plan::Session,
    registration::{Action, Launch, Login, Record, Registration},
    schema::Role,
    store::{self, Store, encode},
    supervisor,
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};

pub struct Work {
    pub id: String,
    pub action: Action,
    pub role: Role,
    pub revision: u32,
    pub previous: Option<String>,
    pub login: Option<Login>,
}

pub enum Transition {
    Replay(Value),
    Execute(Work),
}

pub fn exclusive(store: &Store, name: &str) -> Result<Connection> {
    if !store::name_ok(name) {
        return Err(Fault::Input("profile"));
    }
    let file = store.root.join(format!("{name}.transitions.lock"));
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let lock = Connection::open_with_flags(file, flags)?;
    lock.busy_timeout(std::time::Duration::ZERO)?;
    lock.execute_batch("BEGIN EXCLUSIVE")
        .map_err(|_| Fault::Conflict)?;
    Ok(lock)
}

fn verified(ctx: &Session<'_>, ticket: &Value) -> Result<super::plan::Pending> {
    if ctx.actor != "owner" || ctx.scope.is_some() || ticket["action"] != "service" {
        return Err(Fault::Unavailable);
    }
    let id = ticket["request_id"].as_str().ok_or(Fault::Input("plan"))?;
    let request = ctx.request(id)?;
    request.check(ctx, ticket)?;
    Ok(request)
}

pub fn recorded(ctx: &Session<'_>, ticket: &Value) -> Result<Value> {
    verified(ctx, ticket)?.outcome.ok_or(Fault::Conflict)
}

pub fn begin(
    ctx: &Session<'_>,
    ticket: &Value,
    login: impl FnOnce(Role, &str, u32) -> Result<Login>,
) -> Result<Transition> {
    use Action::*;
    let request = verified(ctx, ticket)?;
    let id = ticket["request_id"].as_str().ok_or(Fault::Input("plan"))?;
    if let Some(recorded) = request.outcome {
        return Ok(Transition::Replay(recorded));
    }
    let (role, action) = lifecycle::verify(ctx, &request)?;
    if !request.approved {
        return Err(Fault::Approval);
    }
    let mut slot = Record::load(ctx.db, ctx.name, role)?;
    let previous = ticket["previous_instance"].as_str().map(str::to_owned);
    let revision = ticket["base_revision"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or(Fault::InvalidResponse)?;
    slot.last = Some(id.to_owned());
    slot.launch = None;
    slot.acknowledged = None;
    let controller_key_digest = ticket["controller_key_digest"].as_str().map(str::to_owned);
    let mut entry = None;
    match action {
        Install => {
            let image = ticket["executable_digest"]
                .as_str()
                .ok_or(Fault::InvalidResponse)?
                .to_owned();
            slot.installed = Some(Registration {
                id: id.to_owned(),
                image,
                login: None,
            });
        }
        Remove => slot.installed = None,
        Enable | Disable => {
            let registered = slot.installed.as_mut().ok_or(Fault::Conflict)?;
            if action == Enable {
                let mut policy = login(role, id, revision)?;
                policy.controller_key_digest = controller_key_digest;
                registered.login = Some(policy);
            }
            let policy = registered.login.as_mut().ok_or(Fault::Conflict)?;
            policy.enabled = false;
            entry = Some(policy.clone());
        }
        Stop | Start | Restart => {
            if action != Start {
                supervisor::stop(
                    ctx.db,
                    ctx.name,
                    role,
                    previous.as_deref().ok_or(Fault::Conflict)?,
                    ctx.now,
                )?;
            }
            if action != Stop {
                slot.launch = Some(Launch {
                    controller_key_digest,
                    request: id.to_owned(),
                    previous: previous.clone(),
                    revision,
                    expires: ticket["expires_at"]
                        .as_i64()
                        .ok_or(Fault::InvalidResponse)?
                        .min(ctx.now.saturating_add(60)),
                    restart: action == Restart,
                });
            }
        }
    }
    slot.save(ctx.db, ctx.name, role)?;
    let work = Work {
        id: id.to_owned(),
        action,
        role,
        revision,
        previous,
        login: entry,
    };
    work.record(ctx, "pending")?;
    Ok(Transition::Execute(work))
}

impl Work {
    pub fn pending(&self, name: &str) -> Value {
        self.receipt(name, "pending")
    }

    fn receipt(&self, name: &str, status: &str) -> Value {
        json!({"profile":name,"role":self.role,"request_id":self.id,"action":"service",
        "service_action":self.action,"base_revision":self.revision,"status":status,"intake":"off"})
    }

    fn record(&self, ctx: &Session<'_>, status: &str) -> Result<Value> {
        let data = self.receipt(ctx.name, status);
        let changed = ctx.db.execute(
            "UPDATE requests SET outcome=?1,approved=0
             WHERE id=?2 AND name=?3 AND actor='owner'",
            params![encode(&data)?, self.id, ctx.name],
        )?;
        if changed != 1 {
            return Err(Fault::Conflict);
        }
        store::record(
            ctx.db,
            ctx.name,
            "owner",
            ctx.now,
            &format!("service_{status}"),
            &self.id,
        )?;
        Ok(data)
    }

    pub fn progress(&self, db: &Connection, name: &str, now: i64) -> Result<bool> {
        let row = Record::load(db, name, self.role)?;
        if row.last.as_ref() != Some(&self.id) {
            return Err(Fault::Conflict);
        }
        let report = supervisor::status(db, name, self.role, now)?;
        if self.action == Action::Stop {
            return self.ended(&report);
        }
        let Some((id, instance)) = row.acknowledged else {
            return Ok(false);
        };
        if id != self.id || report["instance"] != instance || report["running"] == false {
            return Err(Fault::Conflict);
        }
        Ok(report["running"] == true && report["stop_requested"] == false)
    }

    pub fn ended(&self, state: &Value) -> Result<bool> {
        if state["instance"].as_str() != self.previous.as_deref() || state["phase"] == "failed" {
            return Err(Fault::Conflict);
        }
        Ok(state["phase"] == "stopped")
    }

    pub fn finish(&self, ctx: &Session<'_>, success: bool) -> Result<Value> {
        let mut slot = Record::load(ctx.db, ctx.name, self.role)?;
        if ctx.actor != "owner"
            || ctx.scope.is_some()
            || slot.last.as_ref() != Some(&self.id)
            || ctx
                .request(&self.id)?
                .outcome
                .as_ref()
                .is_none_or(|v| v["status"] != "pending")
        {
            return Err(Fault::Conflict);
        }
        slot.launch = None;
        let confirmed = success
            && match self.action {
                Action::Enable => {
                    let login = slot
                        .installed
                        .as_mut()
                        .and_then(|r| r.login.as_mut())
                        .ok_or(Fault::Conflict)?;
                    if login.id != self.id {
                        return Err(Fault::Conflict);
                    }
                    let current = store::load(ctx.db, ctx.name, None)?.0;
                    login.enabled = current == self.revision;
                    login.enabled
                }
                Action::Disable => {
                    slot.installed.as_mut().ok_or(Fault::Conflict)?.login = None;
                    true
                }
                Action::Start | Action::Stop | Action::Restart => {
                    self.progress(ctx.db, ctx.name, ctx.now).unwrap_or(false)
                }
                _ => true,
            };
        slot.save(ctx.db, ctx.name, self.role)?;
        self.record(
            ctx,
            if confirmed {
                "confirmed"
            } else {
                "unconfirmed"
            },
        )
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::setup::{lifecycle::owner, operation::Operation, plan::Change};
    #[test]
    fn lost_responses_do_not_issue_a_second_launch() {
        if rustix::process::geteuid().as_raw() == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(&dir.path().join("profiles"), true).unwrap();
        let ticket = db
            .owner(
                "lab",
                &Operation::Plan {
                    change: Change::Setup {
                        roles: [Role::Worker].into(),
                        settings: Default::default(),
                    },
                    expected: None,
                },
                0,
            )
            .unwrap();
        db.owner(
            "lab",
            &Operation::Apply {
                ticket,
                setup: true,
            },
            1,
        )
        .unwrap();
        let start = |db: &mut Store, p: &Value| {
            owner(db, "lab", 5, |ctx| begin(ctx, p, |_, _, _| unreachable!()))
        };
        for action in [Action::Install, Action::Start] {
            let plan = owner(&mut db, "lab", 2, |ctx| {
                lifecycle::plan(ctx, Role::Worker, action, None)
            })
            .unwrap();
            assert!(matches!(start(&mut db, &plan), Err(Fault::Approval)));
            db.owner(
                "lab",
                &Operation::Approve {
                    ticket: plan.clone(),
                },
                3,
            )
            .unwrap();
            let Transition::Execute(work) = start(&mut db, &plan).unwrap() else {
                panic!()
            };
            let Transition::Replay(queued) = start(&mut db, &plan).unwrap() else {
                panic!()
            };
            assert_eq!(queued["status"], "pending");
            let outcome = owner(&mut db, "lab", 6, |ctx| {
                work.finish(ctx, action == Action::Install)
            })
            .unwrap();
            assert_eq!(
                outcome["status"],
                if action == Action::Install {
                    "confirmed"
                } else {
                    "unconfirmed"
                }
            );
            let Transition::Replay(done) = start(&mut db, &plan).unwrap() else {
                panic!()
            };
            assert_eq!(done, outcome);
            assert!(
                Record::load(&db.conn, "lab", Role::Worker)
                    .unwrap()
                    .launch
                    .is_none()
            );
        }
    }
}
