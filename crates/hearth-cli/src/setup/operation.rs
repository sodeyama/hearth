use hearth_core::names::is_lower_hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::error::{Fault, Result};
use super::plan::{self, Change, Session};
use super::schema::{self, Role};
use super::settings::{Profile, field};
use super::store::{self, Store};
use super::{format, input, roots};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Plan {
        change: Change,
        expected: Option<u32>,
    },
    Validate {
        ticket: Value,
    },
    Diff {
        ticket: Value,
        local: bool,
    },
    Approve {
        ticket: Value,
    },
    Apply {
        ticket: Value,
        setup: bool,
    },
    Status {
        id: String,
    },
    Read {
        key: Option<String>,
        role: Option<Role>,
        effective: bool,
        local: bool,
    },
    Export {
        local: bool,
    },
    Overview,
}

pub fn ticket(text: &str) -> Result<Value> {
    let mut doc = input::json(text)?;
    if doc.get("ok").is_some() {
        if doc["ok"] != true || doc["version"] != 1 || doc.as_object().is_none_or(|m| m.len() != 3)
        {
            return Err(Fault::Input("plan"));
        }
        doc = doc["data"].take();
    }
    if doc["version"] != 1
        || !doc["request_id"]
            .as_str()
            .is_some_and(|s| is_lower_hex(s, 32))
    {
        return Err(Fault::Input("plan"));
    }
    Ok(doc)
}

pub fn current(store: &Store, profile: &str) -> Result<(u32, Profile)> {
    match store::load(&store.conn, profile, None)? {
        (0, _) => Err(Fault::Unavailable),
        pair => Ok(pair),
    }
}

impl Store {
    pub fn owner(&mut self, profile: &str, op: &Operation, now: i64) -> Result<Value> {
        self.owner_clock(profile, op, || now)
    }

    pub fn owner_clock(
        &mut self,
        profile: &str,
        op: &Operation,
        clock: impl Fn() -> i64,
    ) -> Result<Value> {
        super::lifecycle::owner_clock(self, profile, &clock, |ctx| {
            let limit = match op {
                Operation::Approve { ticket } => Some(ticket),
                Operation::Apply { ticket, .. } => {
                    let id = request_id(ctx, ticket)?;
                    ctx.request(id)?.outcome.is_none().then_some(ticket)
                }
                _ => None,
            };
            let value = op.run(ctx)?;
            if let Some(ticket) = limit {
                super::lifecycle::check_deadline(ticket, ctx.now, clock())?
            }
            Ok(value)
        })
    }
}

fn request_id<'a>(ctx: &Session<'_>, ticket: &'a Value) -> Result<&'a str> {
    if ticket["profile"] != ctx.name || ticket["target"] != ctx.host {
        return Err(Fault::Conflict);
    }
    ticket["request_id"].as_str().ok_or(Fault::Input("plan"))
}

impl Operation {
    pub fn creates_store(&self) -> bool {
        matches!(
            self,
            Self::Plan {
                change: Change::Setup { .. } | Change::Import { .. },
                ..
            }
        )
    }

    pub(crate) fn run(&self, ctx: &Session<'_>) -> Result<Value> {
        if !store::name_ok(ctx.name) {
            return Err(Fault::Input("profile"));
        }
        match self {
            Self::Plan { change, expected } => {
                if let Some(rev) = expected
                    && *rev != store::load(ctx.db, ctx.name, None)?.0
                {
                    return Err(Fault::Conflict);
                }
                ctx.plan(change)
            }
            Self::Read {
                key,
                role,
                effective,
                local,
            } => read(ctx, key.as_deref(), *role, *effective, *local),
            Self::Export { local } => format::snapshot(&saved(ctx)?.1, *local),
            Self::Status { id } => {
                let request = ctx.request(id)?;
                if let Some(result) = request.outcome {
                    return Ok(result);
                }
                let stale = if request.ticket["action"] == "service" {
                    super::lifecycle::verify(ctx, &request).is_err()
                } else {
                    request.verified(ctx).is_err()
                };
                let state = if stale {
                    "obsolete"
                } else if request.ticket["approval_required"] == true && !request.approved {
                    "approval_required"
                } else {
                    "pending"
                };
                Ok(
                    json!({"profile":ctx.name,"request_id":id,"status":state,"expires_at":request.ticket["expires_at"]}),
                )
            }
            Self::Overview => {
                let (revision, p) = saved(ctx)?;
                let mut checks = super::diagnose::checks(&p, None)?;
                let observed = super::diagnose::observations(
                    ctx.db,
                    ctx.name,
                    revision,
                    ctx.now,
                    &mut checks,
                )?;
                Ok(
                    json!({"profile":ctx.name,"target":ctx.host,"revision":revision,"roles":p.roles,
                    "status":"saved","intake":"off","services_observed":observed,"checks":checks}),
                )
            }
            Self::Validate { ticket }
            | Self::Diff { ticket, .. }
            | Self::Approve { ticket }
            | Self::Apply { ticket, .. } => {
                let id = request_id(ctx, ticket)?;
                let request = ctx.request(id)?;
                request.check(ctx, ticket)?;
                if ticket["action"] == "service" {
                    if matches!(self, Self::Apply { .. }) {
                        return Err(Fault::Input("action"));
                    }
                    return super::lifecycle::review(
                        ctx,
                        &request,
                        matches!(self, Self::Approve { .. }),
                    );
                }
                match self {
                    Self::Approve { .. } => request.approve(ctx),
                    Self::Apply { setup, .. } => request.apply(ctx, *setup),
                    _ => {
                        let (base, old, new) = request.verified(ctx)?;
                        let mut report = json!({"profile":ctx.name,"target":ctx.host,"revision":base,"request_id":id,
                            "valid":true,"approved":request.approved,"approval_required":ticket["approval_required"],
                            "expires_at":ticket["expires_at"],"action":ticket["action"],"intent_digest":ticket["intent_digest"]});
                        if let Self::Diff { local, .. } = self {
                            report["changes"] = json!(plan::diff(&old, &new, *local)?);
                            report["roles"] = ticket["roles"].clone();
                            report["previous_roles"] = ticket["previous_roles"].clone();
                        }
                        Ok(report)
                    }
                }
            }
        }
    }
}

fn saved(ctx: &Session<'_>) -> Result<(u32, Profile)> {
    let pair = store::load(ctx.db, ctx.name, None)?;
    if pair.0 == 0 {
        return Err(Fault::Unavailable);
    }
    Ok(pair)
}

fn running_controller(ctx: &Session<'_>, known: &Profile) -> Result<Option<(Value, Profile)>> {
    if ctx.scope.is_some() || !known.roles.contains(&Role::Controller) {
        return Ok(None);
    }
    let report = super::supervisor::status(ctx.db, ctx.name, Role::Controller, ctx.now)?;
    if report["running"] != true {
        return Ok(None);
    }
    let revision = report["observed_revision"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Fault::InvalidResponse)?;
    let (_, profile) = store::load(ctx.db, ctx.name, Some(revision))?;
    let resolved = profile.resolved(&roots::base(ctx.root, ctx.name))?;
    Ok(Some((report, resolved)))
}

fn read(
    ctx: &Session<'_>,
    key: Option<&str>,
    role: Option<Role>,
    effective: bool,
    local: bool,
) -> Result<Value> {
    if let Some(k) = key {
        field(k)?;
    }
    let (revision, p) = saved(ctx)?;
    let active = if effective {
        p.resolved(&roots::base(ctx.root, ctx.name))?
    } else {
        p.clone()
    };
    let controller = if effective
        && role.is_none_or(|r| r == Role::Controller)
        && key.is_none_or(|k| k.starts_with("controller."))
    {
        running_controller(ctx, &p)?
    } else {
        None
    };
    let mut settings = Vec::new();
    for f in schema::fields() {
        if f.key != f.setter
            || !p.roles.contains(&f.role)
            || role.is_some_and(|r| r != f.role)
            || key.is_some_and(|k| k != f.key)
        {
            continue;
        }
        let stored = p.settings.contains_key(f.key);
        let value = if effective || stored {
            active.get(f.key)
        } else {
            Value::Null
        };
        let visible = plan::safe(f.key, &value, local)?;
        let mut item = json!({"key":f.key,"value":visible,"redacted":visible!=value,
            "stored":stored,"source":if stored{"profile"}else{"default"},
            "activation":f.activation,"observed":null,"storage_only":f.storage_only});
        if let Some((report, running)) = &controller
            && f.activation == "controller_restart"
        {
            let used = running.get(f.key);
            let shown = plan::safe(f.key, &used, local)?;
            item["observed"] = json!({"value":shown,"redacted":shown!=used,
                "revision":report["observed_revision"],"at":report["observed"],"age_secs":report["age_secs"]});
            item["restart_required"] = (used != value).into();
        }
        settings.push(item);
    }
    if settings.is_empty() {
        return Err(Fault::Input("key"));
    }
    let mut out = json!({"profile":ctx.name,"target":ctx.host,"revision":revision,
        "view":if effective{"profile_defaults"}else{"stored"}});
    if key.is_some() {
        if let Some(item) = settings[0].as_object() {
            out.as_object_mut().unwrap().extend(item.clone());
        }
    } else {
        out["settings"] = Value::Array(settings);
    }
    Ok(out)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn conflict_is_atomic_and_restoring_is_a_fresh_revision() {
        let dir = tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("test"), true).unwrap();
        let first = Operation::Plan {
            expected: Some(0),
            change: Change::Setup {
                roles: [Role::Console].into(),
                settings: Default::default(),
            },
        };
        let plan = store.owner("desk", &first, 0).unwrap();
        assert!(current(&store, "desk").is_err());
        let setup = Operation::Apply {
            ticket: plan,
            setup: true,
        };
        let expire = std::cell::Cell::new(0);
        let deadline = if let Operation::Apply { ticket, .. } = &setup {
            ticket["expires_at"].as_i64().unwrap()
        } else {
            panic!()
        };
        assert_eq!(
            store.owner_clock("desk", &setup, || expire.replace(deadline)),
            Err(Fault::Conflict)
        );
        assert!(current(&store, "desk").is_err());
        let outcome = store.owner("desk", &setup, 1).unwrap();
        assert_eq!(
            store.owner_clock("desk", &setup, || deadline + 1).unwrap(),
            outcome
        );
        assert_eq!(outcome["revision"], 1);
        assert_eq!(store.owner("desk", &first, 2), Err(Fault::Conflict));
        let update = Operation::Plan {
            expected: Some(1),
            change: Change::Set {
                settings: [("console.refresh_secs".into(), json!(10))].into(),
            },
        };
        let a = store.owner("desk", &update, 2).unwrap();
        let b = store.owner("desk", &update, 2).unwrap();
        let commit = |ticket| Operation::Apply {
            ticket,
            setup: false,
        };
        assert_eq!(store.owner("desk", &commit(a), 3).unwrap()["revision"], 2);
        assert_eq!(store.owner("desk", &commit(b), 3), Err(Fault::Conflict));
        let status = Operation::Status {
            id: outcome["request_id"].as_str().unwrap().to_owned(),
        };
        assert_eq!(store.owner("desk", &status, 3).unwrap(), outcome);
        assert_eq!(store.owner("desk", &setup, 3).unwrap(), outcome);
        let back = Operation::Plan {
            expected: None,
            change: Change::Restore { revision: 1 },
        };
        let restore = store.owner("desk", &back, 4).unwrap();
        assert_eq!(
            current(&store, "desk")
                .unwrap()
                .1
                .get("console.refresh_secs"),
            10
        );
        assert_eq!(
            store.owner("desk", &commit(restore), 5).unwrap()["revision"],
            3
        );
        assert_eq!(
            current(&store, "desk")
                .unwrap()
                .1
                .get("console.refresh_secs"),
            5
        );
    }
    #[test]
    fn a_file_and_a_pipe_refer_to_the_same_ticket() {
        let doc = json!({"version":1,"request_id":"0".repeat(32)});
        assert_eq!(ticket(&doc.to_string()).unwrap(), doc);
        let envelope = json!({"version":1,"ok":true,"data":doc});
        assert_eq!(ticket(&envelope.to_string()).unwrap(), doc);
        let mut bad = envelope;
        bad["overrides"] = json!([]);
        assert!(ticket(&bad.to_string()).is_err());
    }
}
