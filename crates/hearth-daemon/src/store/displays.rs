use hearth_client::display::{Grant, Proof};
use rusqlite::{Connection, OptionalExtension, Result, Row, params, types::Type};

fn grant(r: &Row<'_>) -> Result<Grant> {
    let raw: String = r.get(4)?;
    let fields = serde_json::from_str(&raw)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(e)))?;
    Ok(Grant {
        id: r.get(0)?,
        fingerprint: r.get(1)?,
        job: r.get(2)?,
        alias: r.get(3)?,
        fields,
        issued: r.get(5)?,
        expires: r.get(6)?,
        revoked: r.get(7)?,
    })
}

pub fn key(db: &Connection, id: &str) -> Result<Option<String>> {
    db.query_row(
        "SELECT viewer_key FROM display_grants WHERE id=?1",
        [id],
        |r| r.get(0),
    )
    .optional()
}

pub fn owner(db: &Connection, id: &str) -> Result<Option<String>> {
    db.query_row("SELECT owner FROM display_grants WHERE id=?1", [id], |r| {
        r.get(0)
    })
    .optional()
}

pub fn get(db: &Connection, owner: &str, id: &str) -> Result<Option<Grant>> {
    db.query_row(
        "SELECT id,fingerprint,job,alias,fields,issued_s,expires_s,revoked_s FROM display_grants
       WHERE owner=?1 AND id=?2",
        params![owner, id],
        grant,
    )
    .optional()
}

pub fn reserved(db: &Connection, owner: &str, now: i64) -> Result<u32> {
    db.query_row(
        "SELECT COUNT(*) FROM display_grants WHERE owner=?1 AND expires_s>?2 AND revoked_s IS NULL",
        params![owner, now],
        |r| r.get(0),
    )
}

pub fn active(db: &Connection, owner: &str, now: i64) -> Result<Vec<Grant>> {
    db.prepare(
        "SELECT id,fingerprint,job,alias,fields,issued_s,expires_s,revoked_s FROM display_grants
       WHERE owner=?1 AND issued_s<=?2 AND expires_s>?2 AND revoked_s IS NULL ORDER BY id",
    )?
    .query_map(params![owner, now], grant)?
    .collect()
}

pub fn insert(db: &Connection, proof: &Proof, g: &Grant) -> Result<bool> {
    let raw = serde_json::to_string(proof)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let fields = serde_json::to_string(&g.fields)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    Ok(db.execute(
        "INSERT INTO display_grants
       (id,owner,job,viewer_key,fingerprint,alias,fields,issued_s,expires_s,proof)
       VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT DO NOTHING",
        params![
            proof.id,
            proof.owner,
            g.job,
            proof.viewer_key,
            g.fingerprint,
            g.alias,
            fields,
            g.issued,
            g.expires,
            raw
        ],
    )? == 1)
}

pub fn revoke(db: &Connection, owner: &str, id: &str, now: i64) -> Result<bool> {
    Ok(db.execute("UPDATE display_grants SET revoked_s=MAX(issued_s,?1) WHERE owner=?2 AND id=?3 AND revoked_s IS NULL",
       params![now,owner,id])?==1)
}
