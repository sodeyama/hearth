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

pub fn isolated(db: &Connection, root: &Path, name: &str, p: &Profile) -> Result<()> {
    let ours = paths(root, name, p)?;
    if ours.is_empty() {
        return Ok(());
    }
    let mut others = Vec::new();
    let mut stmt = db.prepare("SELECT name FROM revisions WHERE name<>?1 GROUP BY name")?;
    for row in stmt.query_map([name], |r| r.get::<_, String>(0))? {
        let other = row?;
        let (_, profile) = store::load(db, &other, None)?;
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
}
