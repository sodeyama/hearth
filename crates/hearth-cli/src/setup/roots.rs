use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::error::{Fault, Result};
use super::schema::Role;
use super::settings::Profile;
use super::store;

fn resolved(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(Fault::Input("path"));
    }
    let mut pending = Vec::<OsString>::new();
    let mut head = path;
    loop {
        match head.canonicalize() {
            Ok(mut base) => {
                for part in pending.iter().rev() {
                    base.push(part)
                }
                return Ok(base);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if head.is_symlink() {
                    return Err(Fault::Input("path"));
                }
                pending.push(head.file_name().ok_or(Fault::Input("path"))?.to_owned());
                head = head.parent().ok_or(Fault::Input("path"))?;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn controller_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let owner = rustix::process::geteuid().as_raw();
    if path
        .components()
        .any(|v| matches!(v, std::path::Component::ParentDir))
    {
        return Err(Fault::Unavailable);
    }
    let actual = resolved(path)?;
    for base in [path, actual.as_path()] {
        for part in base.ancestors() {
            let m = match part.symlink_metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            if part == base {
                if !m.is_dir() || m.uid() != owner || m.mode() & 0o077 != 0 {
                    return Err(Fault::Unavailable);
                }
            } else if m.is_symlink() && m.uid() == 0 {
                continue;
            } else if !m.is_dir()
                || (m.uid() != 0 && m.uid() != owner)
                || (m.mode() & 0o022 != 0 && !(m.uid() == 0 && m.mode() & 0o1000 != 0))
            {
                return Err(Fault::Unavailable);
            }
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn controller_dir(_path: &Path) -> Result<()> {
    Err(Fault::Unavailable)
}

pub fn controller_key(cfg: &hearth_daemon::GuildConfig, control: bool) -> Result<Option<String>> {
    controller_dir(&cfg.data_dir)?;
    if !control && cfg.peers.is_empty() {
        return Ok(None);
    }
    let meta = cfg.data_dir.join("broker.key").symlink_metadata()?;
    if !meta.is_file() || meta.len() > 65536 {
        return Err(Fault::Unavailable);
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0
            || meta.nlink() != 1
            || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(Fault::Unavailable);
        }
    }
    let key = hearth_daemon::broker_key(&cfg.data_dir)
        .map_err(|_| Fault::Unavailable)?
        .public_key();
    if cfg.peers.iter().any(|p| p.public_key == key) {
        return Err(Fault::Conflict);
    }
    if control {
        hearth_daemon::Broker::check_private_home(cfg, &key).map_err(|_| Fault::Unavailable)?
    }
    Ok(Some(hearth_client::auth::sha256_hex(key.as_bytes())))
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub fn base(root: &Path, name: &str) -> PathBuf {
    root.join("instances").join(name)
}

fn paths(root: &Path, name: &str, p: &Profile) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for role in [Role::Controller, Role::Worker] {
        if p.roles.contains(&role) {
            let setting = p.get(&format!("{}.data_dir", role.name()));
            let dest = base(root, name).join(setting.as_str().ok_or(Fault::InvalidResponse)?);
            let dest = resolved(&dest)?;
            if root.starts_with(&dest) || dest == root.join("settings.db") {
                return Err(Fault::Input("data_dir"));
            }
            dirs.push(dest);
        }
    }
    Ok(dirs)
}

fn credential(p: &Profile, key: &str) -> Result<Option<PathBuf>> {
    p.settings
        .get(key)
        .map(|v| {
            let path = v.as_str().ok_or(Fault::InvalidResponse)?;
            resolved(Path::new(path))
        })
        .transpose()
}

fn shared(a: &Option<PathBuf>, b: &Option<PathBuf>) -> bool {
    let (Some(first), Some(second)) = (a, b) else {
        return false;
    };
    if first == second {
        return true;
    }
    #[cfg(unix)]
    if let (Ok(a), Ok(b)) = (first.metadata(), second.metadata()) {
        use std::os::unix::fs::MetadataExt;
        return a.dev() == b.dev() && a.ino() == b.ino();
    }
    false
}

fn separated(p: &Profile, q: Option<&Profile>) -> Result<()> {
    let worker = credential(p, "worker.identity")?;
    let console = credential(p, "console.identity")?;
    let overlap = if let Some(other) = q {
        let another = credential(other, "worker.identity")?;
        shared(&worker, &another)
            || shared(&console, &another)
            || shared(&worker, &credential(other, "console.identity")?)
    } else {
        shared(&worker, &console)
    };
    if overlap {
        Err(Fault::Conflict)
    } else {
        Ok(())
    }
}

pub fn isolated(db: &Connection, root: &Path, name: &str, p: &Profile) -> Result<()> {
    let ours = paths(root, name, p)?;
    separated(p, None)?;
    if ours.is_empty() && !p.settings.contains_key("console.identity") {
        return Ok(());
    }
    let mut others = Vec::new();
    let mut stmt = db.prepare("SELECT name FROM revisions WHERE name<>?1 GROUP BY name")?;
    for row in stmt.query_map([name], |r| r.get::<_, String>(0))? {
        let other = row?;
        let (_, profile) = store::load(db, &other, None)?;
        separated(p, Some(&profile))?;
        others.extend(paths(root, &other, &profile)?);
    }
    for dest in ours {
        if others.iter().any(|other| overlap(other, &dest)) {
            return Err(Fault::Conflict);
        }
        others.push(dest);
    }
    Ok(())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn require_a_stable_private_parent_before_opening_a_controller() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().as_raw() == 0 {
            return;
        }
        let t = tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let real = root.join("direct");
        let link = root.join("indirect");
        let dest = real.join("new");
        controller_dir(&dest).unwrap();
        std::fs::create_dir(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&real, &link).unwrap();
        controller_dir(&dest).unwrap();
        assert!(controller_dir(&link.join("new")).is_err());
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert!(controller_dir(&dest).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn refuse_aliased_overlapping_or_shared_directories() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("state");
        let store = store::Store::open(&path, true).unwrap();
        let db = &store.conn;
        let root = &store.root;
        let mut p = Profile::default();
        p.roles.insert(Role::Worker);
        db.execute(
            "INSERT INTO revisions(name,revision,body) VALUES('desk',1,?1)",
            [store::encode(&p).unwrap()],
        )
        .unwrap();
        isolated(db, root, "other", &p).unwrap();
        let alias = tmp.path().join("alias");
        symlink(root, &alias).unwrap();
        let reserved = base(&alias, "desk").join("worker-data");
        for bad in [
            reserved.clone(),
            reserved.join("sub"),
            root.join("instances"),
        ] {
            p.settings.insert("worker.data_dir".to_string(), json!(bad));
            assert_eq!(isolated(db, root, "other", &p), Err(Fault::Conflict));
        }
        p.settings
            .insert("worker.data_dir".into(), json!(tmp.path().join("own")));
        isolated(db, root, "other", &p).unwrap();
    }

    #[test]
    fn separate_keys_across_profiles_even_with_aliases() {
        let dir = tempdir().unwrap();
        let key = dir.path().join("member.key");
        std::fs::write(&key, "sample").unwrap();
        let entry = |role: Role, k: &str, v: &Path| Profile {
            roles: [role].into(),
            settings: [(k.into(), json!(v))].into(),
        };
        let member = entry(Role::Console, "console.identity", &key);
        let p = dir.path().join("alias.key");
        let h = dir.path().join("hard.key");
        symlink(&key, &p).unwrap();
        std::fs::hard_link(&key, &h).unwrap();
        for alias in [&key, &p, &h] {
            let worker = entry(Role::Worker, "worker.identity", alias);
            assert_eq!(separated(&worker, Some(&member)), Err(Fault::Conflict));
            assert_eq!(separated(&member, Some(&worker)), Err(Fault::Conflict));
        }
        let different = entry(
            Role::Worker,
            "worker.identity",
            &dir.path().join("other.key"),
        );
        separated(&member, Some(&different)).unwrap();
        separated(&member, Some(&member)).unwrap();
    }
}
