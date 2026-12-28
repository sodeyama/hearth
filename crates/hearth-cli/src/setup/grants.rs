use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::error::{Fault, Result};
use super::schema::Role;
use super::settings::{self, Profile, Roles};
use super::store::{self, Store, decode, encode};

pub const MAX_TTL: i64 = 3600;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    Bootstrap {
        roles: Roles,
    },
    Setting {
        role: Role,
        key: String,
        min: u32,
        max: u32,
    },
}

impl Rule {
    pub fn scope(&self) -> Option<Role> {
        match self {
            Self::Bootstrap { .. } => None,
            Self::Setting { role, .. } => Some(*role),
        }
    }

    fn valid(&self, p: &Profile) -> Result<()> {
        match self {
            Self::Bootstrap { roles } => {
                if roles.is_empty() || !p.roles.is_empty() {
                    return Err(Fault::Conflict);
                }
            }
            Self::Setting {
                role,
                key,
                min,
                max,
            } => {
                let f = settings::field(key)?;
                if f.role != *role || !f.delegable || !p.roles.contains(role) {
                    return Err(Fault::Unavailable);
                }
                if max < min {
                    return Err(Fault::Input("range"));
                }
                settings::check(&f, &json!(min))?;
                settings::check(&f, &json!(max))?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct Permit {
    pub id: String,
    pub profile: String,
    pub uid: u32,
    pub expires_at: i64,
    pub revoked: bool,
    pub rule: Rule,
    pub used: bool,
}

pub fn owner_id() -> Result<u32> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return Ok(rustix::process::geteuid().as_raw());
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    Err(Fault::Unavailable)
}

pub fn separate(uid: u32) -> Result<()> {
    let owner = owner_id()?;
    if owner == 0 || uid == owner || uid == 0 || uid == u32::MAX {
        return Err(Fault::Unavailable);
    }
    Ok(())
}

pub fn lookup(db: &Connection, id: &str) -> Result<Permit> {
    if !hearth_core::names::is_lower_hex(id, 32) {
        return Err(Fault::Unavailable);
    }
    let row = db
        .query_row(
            "SELECT name,uid,expires,revoked,kind,
          EXISTS(SELECT 1 FROM requests WHERE actor=?1 AND outcome IS NOT NULL)
          FROM grants WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, String>(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?
        .ok_or(Fault::Unavailable)?;
    Ok(Permit {
        id: id.into(),
        profile: row.0,
        uid: row.1,
        expires_at: row.2,
        revoked: row.3,
        rule: decode(&row.4)?,
        used: row.5,
    })
}

impl Permit {
    pub fn active(&self, uid: u32, profile: &str, now: i64) -> Result<()> {
        if self.revoked || now >= self.expires_at || self.uid != uid || self.profile != profile {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }
}

impl Store {
    pub fn issue(
        &mut self,
        profile: &str,
        uid: u32,
        ttl: i64,
        rule: Rule,
        now: i64,
    ) -> Result<Permit> {
        separate(uid)?;
        if !(1..=MAX_TTL).contains(&ttl) {
            return Err(Fault::Input("ttl"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (_, p) = store::load(&tx, profile, None)?;
        rule.valid(&p)?;
        let id = store::id()?;
        tx.execute(
            "INSERT INTO grants(id,name,uid,expires,kind) VALUES (?1,?2,?3,?4,?5)",
            params![id, profile, uid, now + ttl, encode(&rule)?],
        )?;
        store::record(&tx, profile, "owner", now, "grant", &id)?;
        let permit = lookup(&tx, &id)?;
        tx.commit()?;
        Ok(permit)
    }

    pub fn revoke(&mut self, profile: &str, id: &str, now: i64) -> Result<Value> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let permit = lookup(&tx, id)?;
        if profile != permit.profile {
            return Err(Fault::Unavailable);
        }
        if !permit.revoked {
            tx.execute("UPDATE grants SET revoked=1 WHERE id=?1", [id])?;
            store::record(&tx, profile, "owner", now, "revoke", id)?;
        }
        tx.commit()?;
        Ok(json!({"id":id,"revoked":true}))
    }

    pub fn grants(&self, profile: &str, now: i64) -> Result<Value> {
        if !store::name_ok(profile) {
            return Err(Fault::Input("profile"));
        }
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM grants WHERE name=?1 ORDER BY rowid DESC LIMIT 257")?;
        let mut out = Vec::new();
        for id in stmt.query_map([profile], |r| r.get::<_, String>(0))? {
            let p = lookup(&self.conn, &id?)?;
            let status = if p.revoked {
                "revoked"
            } else if p.expires_at <= now {
                "expired"
            } else if p.used && matches!(p.rule, Rule::Bootstrap { .. }) {
                "consumed"
            } else {
                "active"
            };
            let mut permit = json!(p);
            permit["status"] = status.into();
            out.push(permit);
        }
        let truncated = out.len() > 256;
        out.truncate(256);
        Ok(json!({"grants":out,"truncated":truncated,"profile":profile,"target":self.installation}))
    }

    pub fn audit(&self, profile: &str) -> Result<Value> {
        if !store::name_ok(profile) {
            return Err(Fault::Input("profile"));
        }
        let mut stmt=self.conn.prepare("SELECT at,audit.actor,action,request,outcome,ticket FROM audit
             LEFT JOIN requests ON audit.request=requests.id WHERE audit.name=?1 ORDER BY seq DESC LIMIT 100")?;
        let mut items = Vec::new();
        let mut rows = stmt.query([profile])?;
        while let Some(row) = rows.next()? {
            let outcome: Value = row
                .get::<_, Option<String>>(4)?
                .as_deref()
                .map(decode)
                .transpose()?
                .unwrap_or_default();
            let ticket: Value = row
                .get::<_, Option<String>>(5)?
                .as_deref()
                .map(decode)
                .transpose()?
                .unwrap_or_default();
            let fields = ticket["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| &c["key"])
                .collect::<Vec<_>>();
            items.push(json!({"at":row.get::<_,i64>(0)?,"actor":row.get::<_,String>(1)?,
                "action":row.get::<_,String>(2)?,"reference":row.get::<_,String>(3)?,"fields":fields,
                "base":ticket["base_revision"],"result_revision":outcome["revision"]}));
        }
        Ok(json!({"profile":profile,"target":self.installation,"events":items}))
    }
}
