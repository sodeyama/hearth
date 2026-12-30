use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};

use super::error::{Fault, Result};
use super::settings::Profile;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS installation(
    slot INTEGER PRIMARY KEY CHECK(slot=1), id TEXT NOT NULL, seal TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS revisions(
    name TEXT NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL,
    PRIMARY KEY(name,revision));
CREATE TABLE IF NOT EXISTS requests(
    id TEXT PRIMARY KEY, name TEXT NOT NULL, actor TEXT NOT NULL,
    base INTEGER NOT NULL, expires INTEGER NOT NULL,
    ticket TEXT NOT NULL, intent TEXT, approved INTEGER NOT NULL DEFAULT 0,
    outcome TEXT);
CREATE INDEX IF NOT EXISTS pending ON requests(expires) WHERE outcome IS NULL;
CREATE TABLE IF NOT EXISTS grants(
    id TEXT PRIMARY KEY, name TEXT NOT NULL, uid INTEGER NOT NULL,
    expires INTEGER NOT NULL, kind TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS for_reader ON grants(name,uid);
CREATE TABLE IF NOT EXISTS audit(
    seq INTEGER PRIMARY KEY, at INTEGER NOT NULL, name TEXT NOT NULL,
    actor TEXT NOT NULL, action TEXT NOT NULL, request TEXT NOT NULL);
";

pub fn id() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Fault::Unavailable)?;
    Ok(hex::encode(bytes))
}

pub fn name_ok(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|_| Fault::InvalidResponse)
}

pub fn decode<T: DeserializeOwned>(s: &str) -> Result<T> {
    serde_json::from_str(s).map_err(|_| Fault::InvalidResponse)
}

pub fn home() -> Result<PathBuf> {
    let root = std::env::var_os("HEARTH_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".hearth")))
        .ok_or(Fault::Unavailable)?;
    if !root.is_absolute() {
        return Err(Fault::Unavailable);
    }
    Ok(root.join("profiles-v1"))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn private_database(path: &Path, filename: &str, create: bool) -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let uid = rustix::process::geteuid().as_raw();
    if create {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(path)?;
    }
    let dir = fs::symlink_metadata(path)?;
    if !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o077 != 0 {
        return Err(Fault::Unavailable);
    }
    let root = path.canonicalize()?;
    for part in root.ancestors() {
        let m = fs::symlink_metadata(part)?;
        let sticky = m.uid() == 0 && m.mode() & 0o1000 != 0;
        if !m.is_dir() || (m.uid() != uid && m.uid() != 0) || (!sticky && m.mode() & 0o022 != 0) {
            return Err(Fault::Unavailable);
        }
    }
    if !matches!(
        filename,
        "settings.db" | "reservations.db" | "trial-claims.db"
    ) {
        return Err(Fault::Unavailable);
    }
    let db = root.join(filename);
    if create {
        use std::os::unix::fs::OpenOptionsExt;
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&db)
        {
            Ok(_) => (),
            Err(e)
                if matches!(filename, "settings.db" | "trial-claims.db")
                    && e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    let m = fs::symlink_metadata(&db)?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != uid || m.mode() & 0o077 != 0 {
        return Err(Fault::Unavailable);
    }
    Ok(db)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn private_database(_path: &Path, _filename: &str, _create: bool) -> Result<PathBuf> {
    Err(Fault::Unavailable)
}

pub struct Store {
    pub conn: Connection,
    pub installation: String,
    pub root: PathBuf,
}

impl Store {
    pub fn open(path: &Path, create: bool) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Fault::Unavailable);
        }
        let file = private_database(path, "settings.db", create)?;
        let mut conn = Connection::open_with_flags(
            &file,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(Duration::from_secs(3))?;
        conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;")?;
        if create {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(TABLES)?;
            tx.execute(
                "INSERT OR IGNORE INTO installation(slot,id,seal) VALUES(1,?1,?2)",
                [id()?, id()?],
            )?;
            tx.commit()?;
        }
        let installation: String =
            conn.query_row("SELECT id FROM installation WHERE slot=1", [], |r| r.get(0))?;
        if !hearth_core::names::is_lower_hex(&installation, 32) {
            return Err(Fault::InvalidResponse);
        }
        Ok(Self {
            conn,
            installation,
            root: file.parent().ok_or(Fault::Unavailable)?.to_owned(),
        })
    }
}

pub fn load(db: &Connection, name: &str, revision: Option<u32>) -> Result<(u32, Profile)> {
    if !name_ok(name) {
        return Err(Fault::Input("profile"));
    }
    let row=db.query_row(
        "SELECT revision,body FROM revisions WHERE name=?1 AND (?2 IS NULL OR revision=?2) ORDER BY revision DESC LIMIT 1",
        params![name,revision],|r|Ok((r.get::<_,u32>(0)?,r.get::<_,String>(1)?))
    ).optional()?;
    match row {
        Some((rev, data)) => {
            let profile: Profile = decode(&data)?;
            profile.validate().map_err(|_| Fault::InvalidResponse)?;
            Ok((rev, profile))
        }
        None if revision.is_none() => Ok((0, Profile::default())),
        None => Err(Fault::Unavailable),
    }
}

pub fn record(
    db: &Connection,
    name: &str,
    actor: &str,
    at: i64,
    action: &str,
    request: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO audit(at,name,actor,action,request) VALUES(?1,?2,?3,?4,?5)",
        params![at, name, actor, action, request],
    )?;
    db.execute(
        "DELETE FROM audit WHERE seq <= (SELECT MAX(seq)-1000 FROM audit)",
        [],
    )?;
    Ok(())
}

impl From<rusqlite::Error> for Fault {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::tempdir;

    #[test]
    fn fresh_stores_have_distinct_ids_and_refuse_unsafe_permissions() {
        let tmp = tempdir().unwrap();
        let dir = tmp.path().join("state");
        assert!(Store::open(&dir, false).is_err());
        assert!(!dir.exists());
        let a = Store::open(&dir, true).unwrap();
        let b = Store::open(&tmp.path().join("other"), true).unwrap();
        assert_ne!(a.installation, b.installation);
        assert_eq!(
            a.installation,
            Store::open(&dir, false).unwrap().installation
        );
        let path = dir.join("settings.db");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        symlink(&dir, tmp.path().join("alias")).unwrap();
        assert!(Store::open(&tmp.path().join("alias"), true).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Store::open(&dir, true).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&path, tmp.path().join("duplicate")).unwrap();
        assert!(Store::open(&dir, false).is_err());
    }
}
