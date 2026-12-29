use hearth_client::device::{Device, Pairing, Target};
use rusqlite::{Connection, OptionalExtension, Result, Row, params};
fn read(row: &Row<'_>) -> Result<Device> {
    Ok(Device {
        target: Target {
            id: row.get(0)?,
            generation: row.get(1)?,
        },
        fingerprint: row.get(2)?,
        registered_at: row.get(3)?,
        revoked_at: row.get(4)?,
        last_seen: row.get(5)?,
        stop_revision: row.get(6)?,
        closed_through: row.get(7)?,
    })
}

pub fn specific(db: &Connection, owner: &str, t: &Target) -> Result<Option<Device>> {
    db.query_row("SELECT id,generation,fingerprint,registered_s,revoked_s,last_seen_s,stop_revision,closed_through
        FROM owner_devices WHERE owner=?1 AND id=?2 AND generation=?3",params![owner,t.id,t.generation],read).optional()
}

pub fn inventory(db: &Connection, owner: &str) -> Result<Vec<Device>> {
    db.prepare("SELECT id,generation,fingerprint,registered_s,revoked_s,last_seen_s,stop_revision,closed_through
        FROM owner_devices AS d WHERE owner=?1 AND generation=(
        SELECT MAX(generation) FROM owner_devices WHERE owner=?1 AND id=d.id)
        ORDER BY id")?.query_map([owner],read)?.collect()
}

pub fn members_home(db: &Connection, domain: &str) -> Result<bool> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version>=30 && db.query_row("SELECT EXISTS(SELECT 1 FROM controller_audience WHERE domain IS NOT NULL AND domain != ?1)",[domain],|r|r.get::<_,bool>(0))? {
        return Ok(false);
    }
    db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM members WHERE id != (handle || '@' || ?1))",
        [domain],
        |r| r.get(0),
    )
}

pub fn compatible(db: &Connection, domain: &str, key: &str) -> Result<bool> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version >= 27 {
        let identity = db
            .query_row(
                "SELECT domain,broker_key FROM private_home WHERE slot=1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((d, k)) = identity {
            return Ok(domain == d && key == k);
        }
    }
    if version >= 1 && !members_home(db, domain)? {
        return Ok(false);
    }
    for (introduced, table) in [(25, "owner_devices"), (26, "display_grants")] {
        if version >= introduced
            && db.query_row(
                &format!(
            "SELECT EXISTS(SELECT 1 FROM {table} WHERE json_extract(proof,'$.guild') IS NOT ?1
            OR json_extract(proof,'$.broker_key') IS NOT ?2)"),
                params![domain, key],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn bind(db: &Connection, domain: &str, key: &str) -> Result<bool> {
    if !compatible(db, domain, key)? || controller_taken(db, key)? {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO private_home(slot,domain,broker_key) VALUES(1,?1,?2)
        ON CONFLICT(slot) DO NOTHING",
        params![domain, key],
    )?;
    Ok(true)
}

fn managed(db: &Connection, key: &str) -> Result<bool> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < 31 {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM managed_bindings WHERE execution=?1)
        OR EXISTS(SELECT 1 FROM managed_pools WHERE enforcer=?1)",
        [key],
        |r| r.get(0),
    )
}

pub fn reserved(db: &Connection, key: &str) -> Result<bool> {
    if managed(db, key)? || super::introductions::occupied(db, key)? {
        return Ok(true);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM private_home WHERE broker_key=?1)",
        [key],
        |r| r.get(0),
    )
}

pub fn member_key(db: &Connection, key: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM members WHERE public_key=?1)",
        [key],
        |row| row.get(0),
    )
}

pub fn control_key(db: &Connection, key: &str) -> Result<bool> {
    if managed(db, key)? {
        return Ok(true);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM owner_devices WHERE device_key=?1)
        OR EXISTS(SELECT 1 FROM display_grants WHERE viewer_key=?1)",
        [key],
        |row| row.get(0),
    )
}

pub fn taken(db: &Connection, key: &str) -> Result<bool> {
    Ok(super::introductions::occupied(db, key)? || occupied(db, key, None)?)
}

pub fn controller_taken(db: &Connection, key: &str) -> Result<bool> {
    Ok(super::introductions::occupied(db, key)?
        || occupied(db, key, Some(chrono::Utc::now().timestamp_millis()))?)
}

pub(super) fn occupied(db: &Connection, key: &str, cutoff: Option<i64>) -> Result<bool> {
    if managed(db, key)? {
        return Ok(true);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM members WHERE public_key=?1)
        OR EXISTS(SELECT 1 FROM leases WHERE worker_key=?1 AND (state='active' OR receipt IS NOT NULL)
            AND (?2 IS NULL OR expires_at>?2 OR receipt IS NOT NULL))
        OR EXISTS(SELECT 1 FROM owner_devices WHERE device_key=?1)
        OR EXISTS(SELECT 1 FROM display_grants WHERE viewer_key=?1)",params![key,cutoff],|row|row.get(0))
}

pub fn insert(db: &Connection, doc: &Pairing, proof: &str, now: i64) -> Result<bool> {
    Ok(db.execute("INSERT INTO owner_devices(id,generation,owner,device_key,fingerprint,request_id,proof,registered_s)
        SELECT ?1,?2,?3,?4,?5,?6,?7,?8 WHERE NOT EXISTS(
            SELECT 1 FROM owner_devices WHERE id=?1 AND owner<>?3)
        ON CONFLICT DO NOTHING",
        params![doc.target.id,doc.target.generation,doc.owner,doc.device_key,doc.fingerprint(),doc.request_id,proof,now])?==1)
}

pub fn revoke(db: &Connection, owner: &str, t: &Target, now: i64) -> Result<()> {
    db.execute(
        "UPDATE owner_devices SET revoked_s=MAX(registered_s,?1,COALESCE(last_seen_s,0),
            COALESCE((SELECT MAX(o.requested_s) FROM stop_targets t JOIN owner_stops o
                ON o.owner=t.owner AND o.request_id=t.request_id
                WHERE t.owner=?2 AND t.device_id=?3 AND t.generation=?4),0),
            COALESCE((SELECT MAX(recorded_ms)/1000 FROM managed_stop_proofs
                WHERE owner=?2 AND device=?3 AND generation=?4),0))
        WHERE owner=?2 AND id=?3 AND generation=?4 AND revoked_s IS NULL",
        params![now, owner, t.id, t.generation],
    )?;
    Ok(())
}

pub fn stop(db: &Connection, owner: &str, id: &str) -> Result<Option<(String, u32)>> {
    db.query_row(
        "SELECT scope,revision FROM owner_stops WHERE owner=?1 AND request_id=?2",
        [owner, id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}
pub fn targets(db: &Connection, owner: &str, id: &str) -> Result<Vec<Device>> {
    db.prepare("SELECT d.id,d.generation,d.fingerprint,d.registered_s,d.revoked_s,d.last_seen_s,d.stop_revision,d.closed_through
        FROM stop_targets AS t JOIN owner_devices AS d
        ON d.owner=t.owner AND d.id=t.device_id AND d.generation=t.generation
        WHERE t.owner=?1 AND t.request_id=?2 ORDER BY t.device_id")?.query_map([owner,id],read)?.collect()
}

pub fn revision(db: &Connection, owner: &str) -> Result<u32> {
    db.query_row(
        "SELECT COALESCE(MAX(revision),0) FROM owner_stops WHERE owner=?1",
        [owner],
        |r| r.get(0),
    )
}

pub(crate) struct Evidence<'a> {
    pub signer: &'a str,
    pub uri: &'a str,
    pub body: &'a [u8],
    pub signature: &'a str,
}

pub fn save_proof(
    db: &Connection,
    owner: &str,
    id: &str,
    signed_ms: i64,
    evidence: &Evidence<'_>,
) -> Result<()> {
    db.execute(
        "INSERT INTO stop_proofs(owner,request_id,signer,uri,signed_ms,body,signature)
        VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            owner,
            id,
            evidence.signer,
            evidence.uri,
            signed_ms,
            evidence.body,
            evidence.signature
        ],
    )?;
    Ok(())
}

pub fn save_stop(
    db: &Connection,
    owner: &str,
    id: &str,
    scope: &str,
    revision: u32,
    now: i64,
    devices: &[Device],
) -> Result<()> {
    db.execute(
        "INSERT INTO owner_stops VALUES(?1,?2,?3,?4,?5)",
        params![owner, id, scope, revision, now],
    )?;
    for device in devices {
        let t = &device.target;
        db.execute(
            "INSERT INTO stop_targets VALUES(?1,?2,?3,?4)",
            params![owner, id, t.id, t.generation],
        )?;
        db.execute(
            "UPDATE owner_devices SET stop_revision=?1 WHERE owner=?2 AND id=?3 AND generation=?4",
            params![revision, owner, t.id, t.generation],
        )?;
    }
    Ok(())
}
