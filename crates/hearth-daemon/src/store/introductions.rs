use crate::{BrokerError, GuildConfig};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Result, params};

#[cfg(test)]
mod tests;

pub fn other_role(db: &Connection, key: &str) -> Result<bool> {
    super::devices::occupied(db, key, None)
}

pub fn expire(db: &Connection, now: i64) -> Result<()> {
    db.execute(
        "UPDATE introductions SET phase='expired'
        WHERE phase IN ('pending','agreed') AND expires<=?1",
        [now],
    )?;
    Ok(())
}

pub fn pending(db: &Connection) -> Result<u32> {
    db.query_row(
        "SELECT COUNT(*) FROM introductions WHERE phase IN ('pending','agreed')",
        [],
        |row| row.get(0),
    )
}

pub fn read(db: &Connection, id: &str) -> Result<Option<Vec<u8>>> {
    db.query_row(
        "SELECT transcript FROM introductions WHERE id=?1",
        [id],
        |r| r.get(0),
    )
    .optional()
}

pub fn save(
    db: &Connection,
    id: &str,
    domain: &str,
    key: &str,
    phase: &str,
    expires: i64,
    bytes: &[u8],
) -> Result<bool> {
    let written = db.execute(
        "INSERT INTO introductions(id,domain,peer_key,phase,expires,transcript)
        VALUES(?1,?2,?3,?4,?5,?6)
        ON CONFLICT(id) DO UPDATE SET phase=excluded.phase, transcript=excluded.transcript
        WHERE domain=excluded.domain AND peer_key=excluded.peer_key AND expires=excluded.expires
        AND (phase NOT IN ('closed','expired') OR excluded.phase='closed')
        ON CONFLICT DO NOTHING",
        params![id, domain, key, phase, expires, bytes],
    )?;
    Ok(written == 1)
}

pub fn occupied(db: &Connection, key: &str) -> Result<bool> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < 29 {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM introductions WHERE peer_key=?1)",
        [key],
        |row| row.get(0),
    )
}

pub fn conflicts(db: &Connection, domain: &str, key: &str) -> Result<bool> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < 29 {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM introductions WHERE domain=?1 OR peer_key=?2)",
        params![domain, key],
        |row| row.get(0),
    )
}

pub fn manual(db: &Connection, config: &GuildConfig) -> Result<bool> {
    for peer in &config.peers {
        if conflicts(db, &peer.domain, &peer.public_key)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn current(db: &Connection, config: &GuildConfig) -> std::result::Result<bool, BrokerError> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < 30 {
        return Ok(true);
    }
    let bytes = serde_json::to_vec(&crate::Broker::audience_for(config))
        .map_err(|_| crate::broker::invalid("cannot check partner list"))?;
    Ok(db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM controller_audience
        WHERE domain IS NOT ?1 OR partners IS NOT ?2)",
        params![config.domain, bytes],
        |r| r.get(0),
    )?)
}

pub fn check_standalone(config: &GuildConfig) -> std::result::Result<(), BrokerError> {
    let path = config.data_dir.canonicalize()?.join("guild.db");
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        _ => return Err(crate::broker::invalid("expected a regular Guild database")),
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = Connection::open_with_flags(path, flags)?;
    if !current(&db, config)? || !manual(&db, config)? {
        return Err(crate::broker::invalid(
            "manual peers conflict with the serving controller or a signed introduction",
        ));
    }
    Ok(())
}
