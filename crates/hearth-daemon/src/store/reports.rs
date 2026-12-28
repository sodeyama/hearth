use super::devices::specific;
use hearth_client::device::{Device, Target};
use rusqlite::{Connection, OptionalExtension, Result, params};

pub struct Registration {
    pub device: Device,
    pub sequence: u32,
    pub digest: Option<String>,
}

pub fn key(db: &Connection, target: &Target) -> Result<Option<String>> {
    db.query_row(
        "SELECT device_key FROM owner_devices WHERE id=?1 AND generation=?2",
        params![target.id, target.generation],
        |r| r.get(0),
    )
    .optional()
}

pub fn find(db: &Connection, t: &Target) -> Result<Option<Registration>> {
    let row = db
        .query_row(
            "SELECT owner,report_sequence,report_digest FROM owner_devices WHERE id=?1 AND generation=?2",
            params![t.id, t.generation],
            |r| Ok((r.get::<_,String>(0)?,r.get(1)?,r.get(2)?)),
        )
        .optional()?;
    let Some((owner, sequence, digest)) = row else {
        return Ok(None);
    };
    Ok(specific(db, &owner, t)?.map(|device| Registration {
        device,
        sequence,
        digest,
    }))
}

pub fn stop(db: &Connection, t: &Target, revision: u32) -> Result<Option<(String, String)>> {
    db.query_row("SELECT s.owner,s.request_id FROM owner_devices d JOIN owner_stops s ON d.owner=s.owner
       JOIN stop_targets a ON a.owner=s.owner AND a.request_id=s.request_id
       WHERE d.id=?1 AND d.generation=?2 AND s.revision=?3 AND a.device_id=d.id AND a.generation=d.generation",
       params![t.id,t.generation,revision],|r|Ok((r.get(0)?,r.get(1)?))).optional()
}

pub fn update(
    db: &Connection,
    t: &Target,
    sequence: u32,
    closed: u32,
    seen: i64,
    digest: &str,
) -> Result<bool> {
    Ok(db.execute("UPDATE owner_devices SET report_sequence=?1, closed_through=?2, last_seen_s=?3, report_digest=?6
        WHERE id=?4 AND generation=?5 AND revoked_s IS NULL AND report_sequence<?1 AND closed_through<=?2 AND ?2<=stop_revision",
        params![sequence,closed,seen,t.id,t.generation,digest])?==1)
}
