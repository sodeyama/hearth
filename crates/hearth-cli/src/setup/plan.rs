use std::collections::BTreeSet;

use hearth_client::auth::sha256_hex;
use hearth_core::SigningPayload;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::error::{Fault, Result};
use super::schema::Role;
use super::settings::{Profile, Roles, Values, field};
use super::store::{self, decode, encode};

pub const LIFETIME: i64 = 900;
pub const INPUT_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Setup { roles: Roles, settings: Values },
    Set { settings: Values },
    Unset { keys: BTreeSet<String> },
    Import { profile: Profile },
    Restore { revision: u32 },
}

impl Change {
    pub fn setup(&self) -> bool {
        matches!(self, Self::Setup { .. })
    }

    pub fn propose(&self, db: &Connection, name: &str, before: &Profile) -> Result<Profile> {
        let mut after = before.clone();
        match self {
            Self::Setup { roles, settings } => {
                if roles.is_empty() {
                    return Err(Fault::Input("role"));
                }
                for key in settings.keys() {
                    if !roles.contains(&field(key)?.role) {
                        return Err(Fault::Input("role"));
                    }
                }
                after.roles.extend(roles);
                after.settings.extend(settings.clone());
            }
            Self::Set { settings } => {
                if before.roles.is_empty() {
                    return Err(Fault::Unavailable);
                }
                if settings.is_empty() {
                    return Err(Fault::Input("assignment"));
                }
                after.settings.extend(settings.clone());
            }
            Self::Unset { keys } => {
                if before.roles.is_empty() {
                    return Err(Fault::Unavailable);
                }
                if keys.is_empty() {
                    return Err(Fault::Input("key"));
                }
                for key in keys {
                    if !before.roles.contains(&field(key)?.role) {
                        return Err(Fault::Input("role"));
                    }
                    after.settings.remove(key);
                }
            }
            Self::Import { profile } => {
                profile.validate()?;
                after.roles.extend(&profile.roles);
                after.settings.extend(profile.settings.clone());
            }
            Self::Restore { revision } => after = store::load(db, name, Some(*revision))?.1,
        }
        after.validate()?;
        if encode(&after)?.len() > INPUT_LIMIT {
            return Err(Fault::Input("profile_size"));
        }
        Ok(after)
    }
}

pub fn safe(key: &str, value: &Value, local: bool) -> Result<Value> {
    if !value.is_null() && field(key)?.private && !local {
        Ok(json!("[private]"))
    } else {
        Ok(value.clone())
    }
}

pub fn diff(before: &Profile, after: &Profile, local: bool) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    let keys = before
        .settings
        .keys()
        .chain(after.settings.keys())
        .collect::<BTreeSet<_>>();
    for key in keys {
        if before.settings.get(key) == after.settings.get(key) {
            continue;
        }
        result.push(json!({"key":key,"before":safe(key,&before.get(key),local)?,
            "after":safe(key,&after.get(key),local)?,"reset":!after.settings.contains_key(key),
            "activation":field(key)?.activation}));
    }
    Ok(result)
}

fn needs_review(old: &Profile, next: &Profile) -> bool {
    old.roles.difference(&next.roles).next().is_some()
        || old.settings.keys().chain(next.settings.keys()).any(|k| {
            if old.get(k) == next.get(k) {
                return false;
            }
            match k.as_str() {
                "controller.listen" => next
                    .get(k)
                    .as_str()
                    .and_then(|s| s.parse::<std::net::SocketAddr>().ok())
                    .is_none_or(|a| !a.ip().is_loopback()),
                "controller.autostart" | "worker.autostart" => next.get(k) == true,
                "controller.domain" | "controller.data_dir" => {
                    old.roles.contains(&Role::Controller)
                }
                "worker.data_dir" | "worker.identity" | "worker.broker" => {
                    old.roles.contains(&Role::Worker)
                }
                "console.identity" | "console.broker" | "console.inbox" => {
                    old.roles.contains(&Role::Console)
                }
                "controller.device_control"
                | "console.broker_key"
                | "controller.peers"
                | "controller.approved_runtimes"
                | "worker.recipients"
                | "worker.visibility"
                | "worker.runtimes" => true,
                _ => k.starts_with("controller.policy."),
            }
        })
}

pub struct Session<'a> {
    pub db: &'a Connection,
    pub name: &'a str,
    pub now: i64,
    pub actor: &'a str,
    pub host: &'a str,
    pub root: &'a std::path::Path,
    pub scope: Option<Role>,
}

impl Session<'_> {
    fn presented(&self, profile: &Profile) -> Roles {
        profile
            .roles
            .iter()
            .copied()
            .filter(|r| self.scope.is_none_or(|limit| *r == limit))
            .collect()
    }

    fn generation(&self) -> Result<Option<u32>> {
        if self.scope.is_some_and(|r| r != Role::Worker) {
            return Ok(None);
        }
        super::enrollment::generation(self.db, self.name)
    }
    fn digest(&self, id: &str, base: u32, expires: i64, change: &Change) -> Result<String> {
        let salt: String =
            self.db
                .query_row("SELECT seal FROM installation WHERE slot=1", [], |row| {
                    row.get(0)
                })?;
        let intent = SigningPayload::new("hearth/local-plan/v1")
            .field(salt)
            .field(self.root.as_os_str().as_encoded_bytes())
            .field(self.actor)
            .field(self.host)
            .field(self.name)
            .field(id)
            .field(base.to_be_bytes())
            .field(expires.to_be_bytes())
            .field(env!("CARGO_PKG_VERSION"))
            .field(encode(change)?);
        Ok(sha256_hex(intent.as_bytes()))
    }
    pub fn plan(&self, change: &Change) -> Result<Value> {
        let (base, old) = store::load(self.db, self.name, None)?;
        let next = change.propose(self.db, self.name, &old)?;
        super::roots::isolated(self.db, self.root, self.name, &next)?;
        let expires = self.now + LIFETIME;
        let id = store::id()?;
        let ticket = json!({"version":1,"request_id":id,"profile":self.name,"target":self.host,
           "intent_digest":self.digest(&id,base,expires,change)?,"device_generation":self.generation()?,
           "base_revision":base,"roles":self.presented(&next),"previous_roles":self.presented(&old),
           "expires_at":expires,"action":if change.setup(){"setup"}else{"config"},
           "approval_required":needs_review(&old,&next),"intake":"off",
           "changes":diff(&old,&next,false)?,"build":env!("CARGO_PKG_VERSION")});
        self.db.execute(
            "DELETE FROM requests WHERE expires<=?1 AND outcome IS NULL",
            [self.now],
        )?;
        let count: u32 = self.db.query_row(
            "SELECT count(*) FROM requests WHERE name=?1 AND actor=?2 AND outcome IS NULL",
            params![self.name, self.actor],
            |r| r.get(0),
        )?;
        if count >= 128 {
            return Err(Fault::Unavailable);
        }
        self.db.execute(
            "INSERT INTO requests(id,name,actor,base,expires,ticket,intent)
            VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                id,
                self.name,
                self.actor,
                base,
                expires,
                encode(&ticket)?,
                encode(change)?
            ],
        )?;
        store::record(self.db, self.name, self.actor, self.now, "plan", &id)?;
        Ok(ticket)
    }

    pub fn request(&self, id: &str) -> Result<Pending> {
        if !hearth_core::names::is_lower_hex(id, 32) {
            return Err(Fault::Input("request_id"));
        }
        let record = self
            .db
            .query_row(
                "SELECT ticket,intent,outcome,approved FROM requests
               WHERE id=?1 AND name=?2 AND actor=?3",
                params![id, self.name, self.actor],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or(Fault::Unavailable)?;
        Ok(Pending {
            ticket: decode(&record.0)?,
            change: record.1.as_deref().map(decode).transpose()?,
            outcome: record.2.as_deref().map(decode).transpose()?,
            approved: record.3,
        })
    }
}

pub struct Pending {
    pub ticket: Value,
    pub change: Option<Change>,
    pub outcome: Option<Value>,
    pub approved: bool,
}

impl Pending {
    pub fn check(&self, ctx: &Session<'_>, ticket: &Value) -> Result<()> {
        if &self.ticket != ticket
            || ticket["target"] != ctx.host
            || ticket["build"] != env!("CARGO_PKG_VERSION")
        {
            return Err(Fault::Conflict);
        }
        Ok(())
    }

    pub fn verified(&self, ctx: &Session<'_>) -> Result<(u32, Profile, Profile)> {
        let (rev, old) = store::load(ctx.db, ctx.name, None)?;
        if self.ticket["device_generation"] != json!(ctx.generation()?)
            || self.ticket["base_revision"] != rev
            || self.ticket["expires_at"]
                .as_i64()
                .is_none_or(|e| e <= ctx.now)
        {
            return Err(Fault::Conflict);
        }
        let change = self.change.as_ref().ok_or(Fault::Conflict)?;
        let id = self.ticket["request_id"].as_str().ok_or(Fault::Conflict)?;
        let expires = self.ticket["expires_at"].as_i64().ok_or(Fault::Conflict)?;
        if self.ticket["intent_digest"] != ctx.digest(id, rev, expires, change)? {
            return Err(Fault::Conflict);
        }
        let new = change.propose(ctx.db, ctx.name, &old)?;
        super::roots::isolated(ctx.db, ctx.root, ctx.name, &new)?;
        if self.ticket["roles"] != json!(ctx.presented(&new))
            || self.ticket["changes"] != json!(diff(&old, &new, false)?)
            || self.ticket["approval_required"] != needs_review(&old, &new)
        {
            return Err(Fault::Conflict);
        }
        Ok((rev, old, new))
    }

    pub fn approve(&self, ctx: &Session<'_>) -> Result<Value> {
        let (_, old, next) = self.verified(ctx)?;
        if ctx.actor != "owner" || !needs_review(&old, &next) {
            return Err(Fault::Unavailable);
        }
        let id = self.ticket["request_id"]
            .as_str()
            .ok_or(Fault::InvalidResponse)?;
        if !self.approved {
            ctx.db.execute(
                "UPDATE requests SET approved=1 WHERE id=?1 AND outcome IS NULL",
                [id],
            )?;
            store::record(ctx.db, ctx.name, ctx.actor, ctx.now, "approve", id)?;
        }
        Ok(json!({"approved":true,"request_id":id,"expires_at":self.ticket["expires_at"]}))
    }

    pub fn apply(&self, ctx: &Session<'_>, setup: bool) -> Result<Value> {
        if self.ticket["action"] != if setup { "setup" } else { "config" } {
            return Err(Fault::Input("action"));
        }
        if let Some(done) = &self.outcome {
            return Ok(done.clone());
        }
        let (base, old, next) = self.verified(ctx)?;
        if needs_review(&old, &next) && !self.approved {
            return Err(Fault::Approval);
        }
        for role in [Role::Controller, Role::Worker] {
            if !old.roles.contains(&role) {
                continue;
            }
            if !next.roles.contains(&role)
                && super::registration::Record::load(ctx.db, ctx.name, role)?
                    .installed
                    .is_some()
            {
                return Err(Fault::Conflict);
            }
            let root = format!("{}.data_dir", role.name());
            let sensitive = match role {
                Role::Controller => old.get("controller.domain") != next.get("controller.domain"),
                Role::Worker => {
                    old.get("worker.identity") != next.get("worker.identity")
                        || old.get("worker.broker") != next.get("worker.broker")
                }
                _ => false,
            };
            if (sensitive || old.get(&root) != next.get(&root) || !next.roles.contains(&role))
                && super::supervisor::running(ctx.root, ctx.name, role)?
            {
                return Err(Fault::Conflict);
            }
        }
        let changed = old != next;
        let revision = base
            .checked_add(u32::from(changed))
            .ok_or(Fault::Conflict)?;
        if changed {
            ctx.db.execute(
                "INSERT INTO revisions(name,revision,body) VALUES(?1,?2,?3)",
                params![ctx.name, revision, encode(&next)?],
            )?;
        }
        let id = self.ticket["request_id"]
            .as_str()
            .ok_or(Fault::InvalidResponse)?;
        let result = json!({"profile":ctx.name,"request_id":id,"revision":revision,"changed":changed,
            "status":"saved","roles":ctx.presented(&next),"intake":"off"});
        ctx.db.execute(
            "UPDATE requests SET outcome=?1,intent=NULL,approved=0 WHERE id=?2",
            params![encode(&result)?, id],
        )?;
        store::record(ctx.db, ctx.name, ctx.actor, ctx.now, "apply", id)?;
        Ok(result)
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn a_plan_is_bound_to_one_private_intent_revision_and_target() {
        let tmp = tempdir().unwrap();
        let store = store::Store::open(&tmp.path().join("a"), true).unwrap();
        let state = Session {
            root: &store.root,
            db: &store.conn,
            name: "test",
            actor: "owner",
            now: 50,
            host: &store.installation,
            scope: None,
        };
        let setup = Change::Setup {
            roles: [Role::Controller].into(),
            settings: [
                ("controller.listen".to_owned(), json!("0.0.0.0:9876")),
                (
                    "controller.data_dir".to_owned(),
                    json!(tmp.path().join("private-legacy")),
                ),
            ]
            .into(),
        };
        let plan = state.plan(&setup).unwrap();
        assert_eq!(plan["approval_required"], true);
        assert!(!plan.to_string().contains("private-legacy"));
        let id = plan["request_id"].as_str().unwrap();
        let pending = state.request(id).unwrap();
        pending.check(&state, &plan).unwrap();
        let mut fake = plan.clone();
        fake["approval_required"] = false.into();
        assert_eq!(pending.check(&state, &fake), Err(Fault::Conflict));
        let wrong = Session {
            host: "another",
            ..state
        };
        assert_eq!(pending.check(&wrong, &plan), Err(Fault::Conflict));
        let late = Session {
            now: 50 + LIFETIME,
            ..state
        };
        assert_eq!(pending.approve(&late), Err(Fault::Conflict));
        assert_eq!(pending.apply(&state, true), Err(Fault::Approval));
        assert_eq!(store::load(&store.conn, "test", None).unwrap().0, 0);
        let stale = state.plan(&setup).unwrap();
        let stale = state
            .request(stale["request_id"].as_str().unwrap())
            .unwrap();
        pending.approve(&state).unwrap();
        let approved = state.request(id).unwrap();
        assert_eq!(approved.apply(&state, false), Err(Fault::Input("action")));
        let result = approved.apply(&state, true).unwrap();
        assert_eq!(
            state.request(id).unwrap().apply(&late, true).unwrap(),
            result
        );
        assert_eq!(result["revision"], 1);
        assert_eq!(stale.approve(&state), Err(Fault::Conflict));
        let repeat = state.plan(&setup).unwrap();
        let repeat = state
            .request(repeat["request_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(repeat.apply(&state, true).unwrap()["changed"], false);
        assert_eq!(store::load(&store.conn, "test", None).unwrap().0, 1);
    }
}
