use super::{
    error::{Fault, Result},
    plan::{LIFETIME, Pending, Session},
    registration::{self, Action, Record},
    roots,
    schema::Role,
    store::{self, Store, encode},
    supervisor,
};
use hearth_client::auth::sha256_hex;
use hearth_core::SigningPayload;
use rusqlite::{TransactionBehavior, params};
use serde_json::{Value, json};

pub fn owner<T>(
    store: &mut Store,
    name: &str,
    now: i64,
    op: impl FnOnce(&Session<'_>) -> Result<T>,
) -> Result<T> {
    owner_clock(store, name, || now, op)
}

pub fn check_deadline(ticket: &Value, start: i64, end: i64) -> Result<()> {
    let expires = ticket["expires_at"].as_i64().ok_or(Fault::Conflict)?;
    if end < start || end >= expires || expires > start.saturating_add(LIFETIME) {
        return Err(Fault::Conflict);
    }
    Ok(())
}

pub fn owner_clock<T>(
    store: &mut Store,
    name: &str,
    clock: impl FnOnce() -> i64,
    op: impl FnOnce(&Session<'_>) -> Result<T>,
) -> Result<T> {
    if !store::name_ok(name) {
        return Err(Fault::Input("profile"));
    }
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = op(&Session {
        db: &tx,
        actor: "owner",
        scope: None,
        root: &store.root,
        name,
        now: clock(),
        host: &store.installation,
    })?;
    tx.commit()?;
    Ok(result)
}

fn home_stamp() -> Result<String> {
    let home = std::env::var_os("HOME").ok_or(Fault::Unavailable)?;
    Ok(sha256_hex(home.as_encoded_bytes()))
}

fn ticket(ctx: &Session<'_>, role: Role, action: Action, id: &str, expires: i64) -> Result<Value> {
    use Action::*;
    if ctx.actor != "owner" || ctx.scope.is_some() {
        return Err(Fault::Unavailable);
    }
    let (revision, p) = store::load(ctx.db, ctx.name, None)?;
    if !p.roles.contains(&role) || role == Role::Console {
        return Err(Fault::Unavailable);
    }
    let state = Record::load(ctx.db, ctx.name, role)?;
    let status = supervisor::status(ctx.db, ctx.name, role, ctx.now)?;
    let held = supervisor::running(ctx.root, ctx.name, role)?;
    let live = if !held {
        Some(false)
    } else if status["running"] == true && status["stop_requested"] == false {
        Some(true)
    } else {
        None
    };
    let image = registration::image(ctx.root)?;
    let autostart = p.get(&format!("{}.autostart", role.name())) == true;
    state.eligible(action, &image, live, autostart)?;
    let mut controller_key = None;
    if matches!(action, Start | Restart | Enable) {
        roots::isolated(ctx.db, ctx.root, ctx.name, &p)?;
        if role == Role::Controller {
            let cfg = p.resolved(&roots::base(ctx.root, ctx.name))?.guild()?;
            controller_key =
                roots::controller_key(&cfg, p.get("controller.device_control") == true)?;
        }
    }
    let login_home = if matches!(action, Enable | Disable) {
        Some(home_stamp()?)
    } else {
        None
    };
    let effects = match action {
        Install => "register_executable",
        Enable => "install_login_entry",
        Disable => "withdraw_login_entry",
        Start => "launch_one_instance",
        Stop => "stop_observed_instance",
        Restart => "replace_after_acknowledged_stop",
        Remove => "forget_registration_keep_data",
    };
    let mut plan = json!({"version":1,"action":"service","service_action":action,"role":role,
        "profile":ctx.name,"target":ctx.host,"base_revision":revision,"request_id":id,
        "device_generation":if role==Role::Worker{super::enrollment::generation(ctx.db,ctx.name)?}else{None},
        "expires_at":expires,"previous_instance":status["instance"],"service_running":live,
        "approval_required":true,"intake":"off","executable_digest":image,"controller_key_digest":controller_key,
        "previous":state.summary(revision),"login_home_digest":login_home,"effect":effects,
        "may_serve_work":role==Role::Controller&&matches!(action,Start|Restart|Enable),
        "build":env!("CARGO_PKG_VERSION")});
    let payload = SigningPayload::new("hearth/service-plan/v1").field(encode(&plan)?);
    plan["intent_digest"] = sha256_hex(payload.as_bytes()).into();
    Ok(plan)
}

pub fn plan(ctx: &Session<'_>, role: Role, action: Action, expected: Option<u32>) -> Result<Value> {
    let id = store::id()?;
    let expires = ctx.now.saturating_add(LIFETIME);
    let plan = ticket(ctx, role, action, &id, expires)?;
    if expected.is_some_and(|n| plan["base_revision"] != n) {
        return Err(Fault::Conflict);
    }
    let base = plan["base_revision"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Fault::InvalidResponse)?;
    ctx.db.execute(
        "DELETE FROM requests WHERE expires<=?1 AND outcome IS NULL",
        [ctx.now],
    )?;
    let count: u32 = ctx.db.query_row(
        "SELECT count(*) FROM requests WHERE name=?1 AND actor='owner' AND outcome IS NULL",
        [ctx.name],
        |r| r.get(0),
    )?;
    if count >= 128 {
        return Err(Fault::Unavailable);
    }
    ctx.db.execute(
        "INSERT INTO requests(id,name,actor,base,expires,ticket) VALUES(?1,?2,'owner',?3,?4,?5)",
        params![id, ctx.name, base, expires, encode(&plan)?],
    )?;
    store::record(ctx.db, ctx.name, "owner", ctx.now, "service_plan", &id)?;
    Ok(plan)
}

pub fn verify(ctx: &Session<'_>, request: &Pending) -> Result<(Role, Action)> {
    let t = &request.ticket;
    let id = t["request_id"].as_str().ok_or(Fault::InvalidResponse)?;
    let end = t["expires_at"].as_i64().ok_or(Fault::InvalidResponse)?;
    if request.outcome.is_some() || ctx.now >= end || end > ctx.now.saturating_add(LIFETIME) {
        return Err(Fault::Conflict);
    }
    let role = serde_json::from_value(t["role"].clone()).map_err(|_| Fault::InvalidResponse)?;
    let action =
        serde_json::from_value(t["service_action"].clone()).map_err(|_| Fault::InvalidResponse)?;
    if &ticket(ctx, role, action, id, end)? != t {
        return Err(Fault::Conflict);
    }
    Ok((role, action))
}

pub fn review(ctx: &Session<'_>, request: &Pending, approve: bool) -> Result<Value> {
    verify(ctx, request)?;
    let mut data = request.ticket.clone();
    if approve && !request.approved {
        let id = data["request_id"].as_str().ok_or(Fault::InvalidResponse)?;
        ctx.db.execute(
            "UPDATE requests SET approved=1 WHERE id=?1 AND outcome IS NULL",
            [id],
        )?;
        store::record(ctx.db, ctx.name, "owner", ctx.now, "service_approve", id)?;
    }
    data["approved"] = (request.approved || approve).into();
    data["valid"] = true.into();
    Ok(data)
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::setup::{operation::Operation, plan::Change};
    #[test]
    fn service_plans_are_separate_from_settings_and_require_the_current_target() {
        if rustix::process::geteuid().as_raw() == 0 {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(&tmp.path().join("profiles"), true).unwrap();
        let p = db
            .owner(
                "home",
                &Operation::Plan {
                    change: Change::Setup {
                        roles: [Role::Worker].into(),
                        settings: Default::default(),
                    },
                    expected: None,
                },
                1,
            )
            .unwrap();
        db.owner(
            "home",
            &Operation::Apply {
                ticket: p,
                setup: true,
            },
            1,
        )
        .unwrap();
        let ticket = owner(&mut db, "home", 2, |ctx| {
            plan(ctx, Role::Worker, Action::Install, Some(1))
        })
        .unwrap();
        let mut altered = ticket.clone();
        altered["service_action"] = "start".into();
        assert_eq!(
            db.owner("home", &Operation::Approve { ticket: altered }, 3),
            Err(Fault::Conflict)
        );
        let approve = Operation::Approve {
            ticket: ticket.clone(),
        };
        assert_eq!(db.owner("other", &approve, 3), Err(Fault::Conflict));
        assert_eq!(db.owner("home", &approve, 3).unwrap()["approved"], true);
        assert_eq!(
            db.owner(
                "home",
                &Operation::Apply {
                    ticket: ticket.clone(),
                    setup: false
                },
                4
            ),
            Err(Fault::Input("action"))
        );
        let status = Operation::Status {
            id: ticket["request_id"].as_str().unwrap().into(),
        };
        assert_eq!(db.owner("home", &status, 5).unwrap()["status"], "pending");
        assert_eq!(
            db.owner("home", &approve, LIFETIME + 2),
            Err(Fault::Conflict)
        );
        assert_eq!(
            db.owner("home", &status, LIFETIME + 2).unwrap()["status"],
            "obsolete"
        );
    }
}
