use crate::{BrokerError, GuildConfig};
use rusqlite::{Connection, OpenFlags, Result, params};

#[cfg(test)]
mod tests;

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
    if !manual(&db, config)? {
        return Err(crate::broker::invalid(
            "manual peers conflict with a signed introduction",
        ));
    }
    Ok(())
}
