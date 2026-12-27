//! Keeping the work that goes to one of our members (RFC-0008 §4.2).

use chrono::{DateTime, Utc};
use hearth_client::api::{Lease, SignedManifest};
use rusqlite::{Connection, OptionalExtension, Result, params};

use super::{Millis, corrupt};

/// Set aside this ID at home. An ID in use must never be released at a peer.
pub fn insert(
    db: &Connection,
    peer: &str,
    lease: &Lease,
    signed: &SignedManifest,
    answers: &[f64],
    hard_end: DateTime<Utc>,
) -> Result<bool> {
    let n = db.execute(
        "INSERT INTO relays (lease_id, peer, lease, answers, hard_end, max_output_bytes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (lease_id) DO NOTHING",
        params![
            lease.lease_id,
            peer,
            serde_json::to_string(lease).map_err(corrupt)?,
            serde_json::to_string(answers).map_err(corrupt)?,
            Millis(hard_end),
            lease.max_output_bytes as u32,
        ],
    )?;
    if n == 0 {
        return Ok(false);
    }
    let text = serde_json::to_string(signed).map_err(corrupt)?;
    db.execute(
        "INSERT INTO relay_jobs (job_id, signed) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
        (&lease.job_id, &text),
    )?;
    db.query_row(
        "SELECT signed = ?2 FROM relay_jobs WHERE job_id = ?1",
        (&lease.job_id, text),
        |row| row.get(0),
    )
}

pub fn begin(
    db: &Connection,
    worker: &str,
    request: &str,
    now: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Result<bool> {
    db.execute(
        "DELETE FROM peer_polls WHERE member_id = ?1 AND until_ms <= ?2",
        (worker, Millis(now)),
    )?;
    Ok(db.execute(
        "INSERT INTO peer_polls VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
        (worker, request, Millis(until)),
    )? == 1)
}

pub fn waiting(db: &Connection, request: &str, now: DateTime<Utc>) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM peer_polls WHERE sha256 = ?1 AND until_ms > ?2)",
        (request, Millis(now)),
        |row| row.get(0),
    )
}

pub fn end(db: &Connection, request: &str) -> Result<()> {
    db.execute("DELETE FROM peer_polls WHERE sha256 = ?1", [request])?;
    Ok(())
}

pub struct Held {
    pub peer: String,
    pub lease: Lease,
    pub output: Option<String>,
    pub answers: Vec<f64>,
}

pub fn held(db: &Connection, member: &str, id: &str, now: DateTime<Utc>) -> Result<Option<Held>> {
    db.prepare_cached(
        "SELECT r.peer, r.lease, r.output_sha256, r.answers, b.expires_at
         FROM relays r JOIN borrowed_leases b USING (peer, lease_id)
         WHERE r.lease_id = ?2 AND b.member_id = ?1 AND b.state = 'held' AND b.expires_at > ?3
           AND NOT EXISTS (SELECT 1 FROM relay_queue q WHERE q.lease_id = ?2)",
    )?
    .query_row((member, id, Millis(now)), |row| {
        let mut lease: Lease = serde_json::from_str(&row.get::<_, String>(1)?).map_err(corrupt)?;
        lease.expires_at = row.get::<_, Millis>(4)?.0;
        Ok(Held {
            peer: row.get(0)?,
            lease,
            output: row.get(2)?,
            answers: serde_json::from_str(&row.get::<_, String>(3)?).map_err(corrupt)?,
        })
    })
    .optional()
}

pub fn owner(db: &Connection, member: &str, id: &str) -> Result<Option<String>> {
    db.prepare_cached(
        "SELECT r.peer FROM relays r JOIN borrowed_leases b USING (peer, lease_id)
         WHERE r.lease_id = ?1 AND b.member_id = ?2",
    )?
    .query_row((id, member), |row| row.get(0))
    .optional()
}

/// A held lease goes back unused. A delivered one needs its output and receipt sent.
pub fn enqueue(db: &Connection, peer: &str, id: &str, now: DateTime<Utc>) -> Result<()> {
    db.execute(
        "INSERT INTO relay_queue (peer, lease_id, next_try) VALUES (?1, ?2, ?3)",
        (peer, id, Millis(now)),
    )?;
    Ok(())
}

/// Never undo a receipt or a return with the reply to an earlier renewal.
pub fn extend(
    db: &Connection,
    peer: &str,
    id: &str,
    expires: DateTime<Utc>,
) -> Result<DateTime<Utc>> {
    db.query_row(
        "UPDATE borrowed_leases SET expires_at = MAX(expires_at, MIN(?3,
             (SELECT hard_end FROM relays WHERE lease_id = ?2)))
         WHERE peer = ?1 AND lease_id = ?2 AND state = 'held'
         RETURNING expires_at",
        (peer, id, Millis(expires)),
        |row| Ok(row.get::<_, Millis>(0)?.0),
    )
}

/// Try older messages first. Reserve the next attempt before using the network.
/// If a process dies the work will still be here.
pub fn next(db: &Connection, peer: &str, now: DateTime<Utc>) -> Result<Option<(String, bool)>> {
    let due = db
        .prepare_cached(
            "SELECT q.lease_id, b.state <> 'delivered' FROM relay_queue q
         JOIN borrowed_leases b USING (peer, lease_id)
         WHERE q.peer = ?1 AND q.next_try <= ?2 ORDER BY q.next_try LIMIT 1",
        )?
        .query_row((peer, Millis(now)), |row| {
            Ok((row.get::<_, String>(0)?, row.get(1)?))
        })
        .optional()?;
    if let Some((id, _)) = &due {
        db.execute(
            "UPDATE relay_queue SET next_try = ?2 WHERE lease_id = ?1",
            (id, Millis(now + chrono::Duration::seconds(10))),
        )?;
    }
    Ok(due)
}

/// Stop retrying an unused offer when we know it can no longer be active.
pub fn expire_returns(db: &Connection, now: DateTime<Utc>) -> Result<()> {
    db.execute(
        "DELETE FROM relay_queue WHERE EXISTS (
            SELECT 1 FROM borrowed_leases b WHERE b.peer = relay_queue.peer
            AND b.lease_id = relay_queue.lease_id AND b.state = 'returned' AND b.expires_at <= ?1)",
        [Millis(now)],
    )?;
    Ok(())
}

pub fn sent(db: &Connection, peer: &str, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM relay_queue WHERE peer = ?1 AND lease_id = ?2",
        (peer, id),
    )?;
    Ok(())
}

pub fn saved(db: &Connection, peer: &str, id: &str) -> Result<Option<Lease>> {
    let text = db
        .query_row(
            "SELECT lease FROM relays WHERE peer = ?1 AND lease_id = ?2",
            (peer, id),
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    text.map(|json| serde_json::from_str(&json).map_err(corrupt))
        .transpose()
}

/// The local half of a delivery. Only a relayed lease has a saved input,
/// whether our member wrote it or scored it.
pub struct Delivered {
    pub peer: String,
    pub member: String,
    pub lease: Lease,
    pub answers: Vec<f64>,
    pub output: String,
    pub receipt: hearth_core::ShardReceipt,
}

pub fn delivered(db: &Connection, id: &str) -> Result<Option<Delivered>> {
    db.query_row(
        "SELECT r.peer, r.lease, r.answers, r.output_sha256, b.receipt, b.member_id
         FROM relays r JOIN borrowed_leases b USING (peer, lease_id)
         WHERE r.lease_id = ?1 AND b.receipt IS NOT NULL",
        [id],
        |row| {
            Ok(Delivered {
                peer: row.get(0)?,
                member: row.get(5)?,
                lease: serde_json::from_str(&row.get::<_, String>(1)?).map_err(corrupt)?,
                answers: serde_json::from_str(&row.get::<_, String>(2)?).map_err(corrupt)?,
                output: row.get(3)?,
                receipt: serde_json::from_str(&row.get::<_, String>(4)?).map_err(corrupt)?,
            })
        },
    )
    .optional()
}
