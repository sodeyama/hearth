use super::{
    error::{Fault, Result},
    roots,
    schema::Role,
    store::{self, Store},
};
use hearth_client::{
    control::endpoint,
    device::{Pairing, Target},
};
use hearth_core::SecretKey;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

const SQL: &str = "CREATE TABLE IF NOT EXISTS enrollments(
 name TEXT NOT NULL, nonce TEXT NOT NULL UNIQUE, proof TEXT NOT NULL, broker TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('pending','confirmed','revoked')),
 sequence INTEGER NOT NULL DEFAULT 0, closed INTEGER NOT NULL DEFAULT 0,
 confirmed INTEGER NOT NULL DEFAULT 0, last_reply INTEGER) STRICT;
CREATE INDEX IF NOT EXISTS device_history ON enrollments(name)";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    kind: String,
    request: String,
    secret: String,
}

fn key_path(root: &Path, nonce: &str) -> std::path::PathBuf {
    root.join(format!("device-{nonce}.key"))
}
fn save(root: &Path, nonce: &str, key: &SecretKey) -> Result<()> {
    let mut opt = OpenOptions::new();
    opt.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opt.mode(0o600);
    }
    let mut f = opt.open(key_path(root, nonce))?;
    let data = KeyFile {
        kind: "hearth/device-control/v1".into(),
        request: nonce.into(),
        secret: key.to_secret_hex(),
    };
    f.write_all(store::encode(&data)?.as_bytes())?;
    f.sync_all()?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}

pub(super) fn key(root: &Path, doc: &Pairing) -> Result<SecretKey> {
    if !doc.authentic() {
        return Err(Fault::InvalidResponse);
    }
    let path = key_path(root, &doc.request_id);
    let m = std::fs::symlink_metadata(&path)?;
    if !m.is_file() || m.len() > 512 {
        return Err(Fault::Unavailable);
    }
    let file = File::open(path)?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::fs::MetadataExt;
        let f = file.metadata()?;
        if m.dev() != f.dev()
            || m.ino() != f.ino()
            || f.uid() != rustix::process::geteuid().as_raw()
            || f.nlink() != 1
            || f.mode() & 0o077 != 0
        {
            return Err(Fault::Unavailable);
        }
    }
    let mut raw = String::new();
    file.take(513).read_to_string(&mut raw)?;
    let k: KeyFile = store::decode(&raw)?;
    let key = SecretKey::from_secret_hex(&k.secret).map_err(|_| Fault::Unavailable)?;
    if k.kind != "hearth/device-control/v1"
        || k.request != doc.request_id
        || key.public_key() != doc.device_key
    {
        return Err(Fault::Unavailable);
    }
    Ok(key)
}

pub(super) fn binding_changed(db: &Connection, name: &str, now: i64) -> Result<()> {
    let (revision, p) = store::load(db, name, None)?;
    if !p.roles.contains(&Role::Worker) {
        return Err(Fault::Conflict);
    }
    let next = revision.checked_add(1).ok_or(Fault::Conflict)?;
    db.execute(
        "INSERT INTO revisions(name,revision,body) VALUES(?1,?2,?3)",
        params![name, next, store::encode(&p)?],
    )?;
    let mut grants =
        db.prepare("SELECT id,kind FROM grants WHERE name=?1 AND revoked=0 AND expires>?2")?;
    let records = grants
        .query_map(params![name, now], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, kind) in records {
        if store::decode::<super::grants::Rule>(&kind)?.scope() == Some(Role::Worker) {
            db.execute("UPDATE grants SET revoked=1 WHERE id=?1", [&id])?;
            store::record(db, name, "owner", now, "revoke_device_grant", &id)?;
        }
    }
    Ok(())
}

pub(super) fn generation(db: &Connection, name: &str) -> Result<Option<u32>> {
    Ok(latest(db, name)?.map(|e| e.pairing.target.generation))
}

pub struct Enrollment {
    pub pairing: Pairing,
    pub state: String,
    pub(super) url: String,
    pub(super) sequence: u32,
    pub(super) closed: u32,
    pub(super) confirmed: u32,
    last: Option<i64>,
}

impl Enrollment {
    pub fn pending_ack(&self) -> bool {
        self.state == "confirmed" && self.closed > self.confirmed
    }
    pub fn summary(&self) -> Value {
        json!({"target":self.pairing.target,"fingerprint":self.pairing.fingerprint(),"state":self.state,
          "intake":"off","last_attempt":self.sequence,"scope":"control-only","last_reply":self.last,"observed_stop":self.closed,"acknowledged":self.confirmed,
          "owner":self.pairing.owner,"broker_key":self.pairing.broker_key,"expires":self.pairing.expires})
    }
}

pub fn latest(db: &Connection, name: &str) -> Result<Option<Enrollment>> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='enrollments')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let row = db
        .query_row(
            "SELECT proof,broker,state,sequence,closed,confirmed,last_reply,nonce FROM enrollments
       WHERE name=?1 ORDER BY rowid DESC LIMIT 1",
            [name],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get::<_, String>(7)?,
                ))
            },
        )
        .optional()?;
    let Some((raw, url, state, sequence, closed, confirmed, last, nonce)) = row else {
        return Ok(None);
    };
    let pairing: Pairing = store::decode(&raw)?;
    if !pairing.authentic() || pairing.request_id != nonce || !endpoint(&url) || confirmed > closed
    {
        return Err(Fault::InvalidResponse);
    }
    Ok(Some(Enrollment {
        pairing,
        url,
        state,
        sequence,
        closed,
        confirmed,
        last,
    }))
}

pub(super) fn configured(db: &Connection, root: &Path, name: &str) -> Result<String> {
    let (_, p) = store::load(db, name, None)?;
    if !p.roles.contains(&Role::Worker) {
        return Err(Fault::Unavailable);
    }
    roots::isolated(db, root, name, &p)?;
    let url = p.get("worker.broker");
    let url = url
        .as_str()
        .filter(|s| endpoint(s))
        .ok_or(Fault::Input("worker.broker"))?;
    Ok(url.into())
}

pub struct Intent<'a> {
    pub owner: &'a str,
    pub broker_key: &'a str,
    pub replacement: Option<Target>,
    pub renew: Option<&'a str>,
}

pub fn prepare(s: &mut Store, name: &str, request: Intent<'_>, now: i64) -> Result<Pairing> {
    let tx = s
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let url = configured(&tx, &s.root, name)?;
    tx.execute_batch(SQL)?;
    let last = latest(&tx, name)?;
    let target = if let Some(ref old) = last {
        let p = &old.pairing;
        if request.owner != p.owner || request.broker_key != p.broker_key || url != old.url {
            return Err(Fault::Conflict);
        }
        if old.state == "revoked" {
            let next = p.target.generation.checked_add(1).ok_or(Fault::Conflict)?;
            let t = Target {
                id: p.target.id.clone(),
                generation: next,
            };
            if request.replacement.as_ref() != Some(&t) || request.renew.is_some() {
                return Err(Fault::Conflict);
            }
            t
        } else {
            if old.state != "pending"
                || request.replacement.as_ref().is_some_and(|t| t != &p.target)
            {
                return Err(Fault::Conflict);
            }
            if request.renew.is_none() && p.current(now) {
                key(&s.root, p)?;
                return Ok(p.clone());
            }
            if now < p.expires || request.renew != Some(p.fingerprint().as_str()) {
                return Err(Fault::Conflict);
            }
            p.target.clone()
        }
    } else {
        if request.renew.is_some() {
            return Err(Fault::Conflict);
        }
        match request.replacement {
            Some(t) if t.valid() && t.generation > 1 => t,
            Some(_) => return Err(Fault::Input("generation")),
            None => Target {
                id: store::id()?,
                generation: 1,
            },
        }
    };
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|_| Fault::Unavailable)?;
    let key = SecretKey::from_seed(seed);
    let nonce = store::id()?;
    let proof = Pairing::issue(request.owner, request.broker_key, target, &nonce, &key, now)
        .ok_or(Fault::Input("pairing"))?;
    tx.execute(
        "INSERT INTO enrollments(name,nonce,proof,broker,state) VALUES(?1,?2,?3,?4,'pending')",
        params![name, nonce, store::encode(&proof)?, url],
    )?;
    binding_changed(&tx, name, now)?;
    store::record(&tx, name, "owner", now, "enroll", &nonce)?;
    save(&s.root, &nonce, &key)?;
    tx.commit()?;
    Ok(proof)
}
