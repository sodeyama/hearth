use super::{Fault, Result, Route, store};
use hearth_client::device::{Device, Target};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

const CREATE: &str = "CREATE TABLE IF NOT EXISTS console_labels(
    authority TEXT NOT NULL, device TEXT NOT NULL, generation INTEGER NOT NULL,
    fingerprint TEXT NOT NULL, label TEXT NOT NULL,
    PRIMARY KEY(authority, device)) STRICT";

pub type Labels = BTreeMap<String, String>;

pub fn valid_label(s: &str) -> bool {
    s.len() <= 12
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn visible(db: &Connection, account: &str, devices: &[Device]) -> Result<Labels> {
    let mut result = Labels::new();
    if !db
        .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='console_labels'")?
        .exists([])?
    {
        return Ok(result);
    }
    let mut read = db.prepare(
        "SELECT label FROM console_labels WHERE authority=?1
        AND device=?2 AND generation=?3 AND fingerprint=?4",
    )?;
    for d in devices {
        let row: Option<String> = read
            .query_row(
                params![account, d.target.id, d.target.generation, d.fingerprint],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(label) = row {
            if !valid_label(&label) || result.values().any(|v| v.eq_ignore_ascii_case(&label)) {
                return Err(Fault::InvalidResponse);
            }
            result.insert(d.target.id.clone(), label);
        }
    }
    Ok(result)
}

fn update(
    db: &Connection,
    account: &str,
    devices: &[Device],
    target: &Target,
    label: Option<&str>,
) -> Result<()> {
    let d = devices
        .iter()
        .find(|d| d.target == *target)
        .ok_or(Fault::Conflict)?;
    if label.is_some_and(|s| !valid_label(s)) {
        return Err(Fault::Input("name"));
    }
    db.execute_batch(CREATE)?;
    if let Some(name) = label {
        if d.revoked_at.is_some()
            || visible(db, account, devices)?
                .iter()
                .any(|(id, v)| id != &target.id && name.eq_ignore_ascii_case(v))
        {
            return Err(Fault::Conflict);
        }
        let changed = db.execute(
            "INSERT INTO console_labels(authority,device,generation,fingerprint,label)
             VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(authority,device) DO UPDATE SET generation=excluded.generation,
             fingerprint=excluded.fingerprint, label=excluded.label WHERE
             generation<excluded.generation OR
             (generation=excluded.generation AND fingerprint=excluded.fingerprint)",
            params![account, target.id, target.generation, d.fingerprint, name],
        )?;
        if changed != 1 {
            return Err(Fault::Conflict);
        }
    } else {
        db.execute(
            "DELETE FROM console_labels WHERE authority=?1 AND device=?2
            AND generation=?3 AND fingerprint=?4",
            params![account, target.id, target.generation, d.fingerprint],
        )?;
    }
    Ok(())
}

impl Route {
    pub fn labels(&self, devices: &[Device]) -> Result<Labels> {
        let mut s = store::Store::open(&store::home()?, false)?;
        s.conn.busy_timeout(std::time::Duration::ZERO)?;
        let tx = s.conn.transaction()?;
        if self.installation != s.installation
            || store::load(&tx, &self.name, None)?.0 != self.revision
        {
            return Err(Fault::Conflict);
        }
        visible(&tx, &self.authority()?, devices)
    }

    pub fn set_label(
        &self,
        devices: &[Device],
        target: &Target,
        label: Option<&str>,
    ) -> Result<()> {
        self.transaction(|db, account| update(db, account, devices, target, label))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(n: u32) -> Device {
        Device {
            target: Target {
                id: format!("{n:032x}"),
                generation: 1,
            },
            fingerprint: format!("{n:064x}"),
            registered_at: 1,
            revoked_at: None,
            last_seen: None,
            stop_revision: 0,
            closed_through: 0,
        }
    }

    #[test]
    fn local_names_are_scoped_to_one_exact_pairing() {
        let db = Connection::open_in_memory().unwrap();
        let rows = [device(1), device(2)];
        let one = &rows[0].target;
        assert!(visible(&db, "desk", &rows).unwrap().is_empty());
        for s in [
            "",
            "1",
            "bad name",
            "invalid!",
            "x\n",
            "a\u{202e}",
            "LongerThan012",
        ] {
            assert!(update(&db, "desk", &rows, one, Some(s)).is_err());
        }
        for _ in 0..2 {
            update(&db, "desk", &rows, one, Some("Worker-1_abc")).unwrap();
        }
        assert!(update(&db, "desk", &rows, &rows[1].target, Some("worker-1_ABC")).is_err());
        assert_eq!(
            visible(&db, "desk", &rows).unwrap()[&one.id],
            "Worker-1_abc"
        );
        assert!(visible(&db, "other", &rows).unwrap().is_empty());
        let mut other = rows.clone();
        other[0].fingerprint = "f".repeat(64);
        assert!(visible(&db, "desk", &other).unwrap().is_empty());
        assert!(update(&db, "desk", &other, one, Some("changed")).is_err());
        other[0].target.generation += 1;
        assert!(update(&db, "desk", &other, one, None).is_err());
        assert!(visible(&db, "desk", &other).unwrap().is_empty());
        let replacement = other[0].target.clone();
        update(&db, "desk", &other, &replacement, Some("new")).unwrap();
        assert!(update(&db, "desk", &rows, one, Some("old")).is_err());
        update(&db, "desk", &rows, one, None).unwrap();
        other[0].revoked_at = Some(2);
        assert!(update(&db, "desk", &other, &replacement, Some("bad")).is_err());
        assert_eq!(visible(&db, "desk", &other).unwrap()[&one.id], "new");
        update(&db, "desk", &other, &replacement, None).unwrap();
        assert!(visible(&db, "desk", &other).unwrap().is_empty());
    }
}
