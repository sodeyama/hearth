//! Work of our members for another Guild.

use chrono::{DateTime, Utc};
use hearth_client::api::Lease;
use hearth_core::{AccountEntry, LeaseOutcome, PeerCredit, ShardReceipt};
use rusqlite::{Connection, OptionalExtension, Result, params};

use super::{Millis, account, corrupt};

pub fn publication_cases(db: &Connection, peer: &str) -> Result<u64> {
    db.prepare_cached("SELECT COUNT(*) FROM peer_publications WHERE peer = ?1 AND state = 'case'")?
        .query_row([peer], |row| row.get::<_, i64>(0).map(i64::cast_unsigned))
}

pub fn pending_publications(db: &Connection, peer: &str) -> Result<u64> {
    db.prepare_cached(
        "SELECT COUNT(*) FROM peer_publications WHERE peer = ?1 AND state = 'pending'",
    )?
    .query_row([peer], |row| row.get::<_, i64>(0).map(i64::cast_unsigned))
}

pub fn credit(db: &Connection, peer: &str) -> Result<PeerCredit> {
    let (delivered_ncu, written_off_ncu) = db
        .query_row(
            "SELECT delivered_ncu, written_off_ncu FROM peer_credit WHERE peer = ?1",
            [peer],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    let mut credit = PeerCredit {
        delivered_ncu,
        held_ncu: 0.0,
        owed_ncu: account(db, peer)?.total_ncu,
        written_off_ncu,
    };
    let mut held = db.prepare_cached(
        "SELECT quoted_ncu FROM borrowed_leases WHERE peer = ?1 AND state = 'held'",
    )?;
    for quote in held.query_map([peer], |row| row.get(0))? {
        credit.count_held(quote?);
    }
    Ok(credit)
}

pub fn smallest_held(db: &Connection, peer: &str) -> Result<Option<f64>> {
    db.query_row(
        "SELECT MIN(quoted_ncu) FROM borrowed_leases WHERE peer = ?1 AND state = 'held'",
        [peer],
        |row| row.get(0),
    )
}

pub fn save_credit(db: &Connection, peer: &str, credit: &PeerCredit) -> Result<()> {
    db.execute(
        "INSERT INTO peer_credit (peer, delivered_ncu, written_off_ncu) VALUES (?1, ?2, ?3)
         ON CONFLICT (peer) DO UPDATE SET delivered_ncu = excluded.delivered_ncu,
                                         written_off_ncu = excluded.written_off_ncu",
        params![peer, credit.delivered_ncu, credit.written_off_ncu],
    )?;
    Ok(())
}

pub fn hold(db: &Connection, peer: &str, member: &str, lease: &Lease) -> Result<bool> {
    let n = db.execute(
        "INSERT INTO borrowed_leases
            (peer, lease_id, member_id, job_id, shard_index, runtime, quoted_ncu, expires_at, state)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'held'
         WHERE NOT EXISTS (SELECT 1 FROM received_entries WHERE peer = ?1 AND lease_id = ?2)
           AND NOT EXISTS (SELECT 1 FROM leases WHERE id = ?2)
           AND NOT EXISTS (SELECT 1 FROM borrowed_leases WHERE lease_id = ?2)",
        params![
            peer,
            lease.lease_id,
            member,
            lease.job_id,
            lease.shard_index,
            lease.runtime,
            lease.quoted_ncu,
            Millis(lease.expires_at)
        ],
    )?;
    Ok(n == 1)
}

/// A delivery keeps counting even if the lease ran out before the answer came.
pub fn expire(db: &Connection, now: DateTime<Utc>) -> Result<()> {
    db.execute(
        "UPDATE borrowed_leases SET state = 'returned' WHERE state = 'held' AND expires_at <= ?1",
        [Millis(now)],
    )?;
    Ok(())
}

pub fn give_back(db: &Connection, peer: &str, lease: &str) -> Result<bool> {
    let n = db.execute(
        "UPDATE borrowed_leases SET state = 'returned'
         WHERE peer = ?1 AND lease_id = ?2 AND state IN ('held', 'returned')",
        (peer, lease),
    )?;
    Ok(n == 1)
}

/// A lease we still hold or a delivery that the peer has not decided.
pub fn open(db: &Connection, peer: &str) -> Result<u64> {
    db.query_row(
        "SELECT COUNT(*) FROM borrowed_leases WHERE peer = ?1 AND state IN ('held', 'delivered')",
        [peer],
        |row| row.get::<_, i64>(0).map(i64::cast_unsigned),
    )
}

/// Lifetime earnings at the local quotes. Only the member's spendable balance decays.
pub fn earnings(db: &Connection, peer: &str) -> Result<Vec<(String, f64)>> {
    db.prepare(
        "SELECT member_id, TOTAL(quoted_ncu) FROM borrowed_leases
         WHERE peer = ?1 AND state = 'paid' GROUP BY member_id ORDER BY member_id",
    )?
    .query_map([peer], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

/// A duplicate must be the very same receipt, even after a verdict.
pub fn delivery(
    db: &Connection,
    peer: &str,
    lease: &str,
    pending_only: bool,
) -> Result<Option<ShardReceipt>> {
    let json = db
        .query_row(
            "SELECT receipt FROM borrowed_leases
         WHERE peer = ?1 AND lease_id = ?2 AND receipt IS NOT NULL
           AND (NOT ?3 OR state = 'delivered')",
            (peer, lease, pending_only),
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    json.map(|text| serde_json::from_str(&text).map_err(corrupt))
        .transpose()
}

/// An account may already have decided this delivery while we waited.
pub fn refused(db: &Connection, peer: &str, lease: &str) -> Result<()> {
    db.execute(
        "UPDATE borrowed_leases SET state = 'refused'
         WHERE peer = ?1 AND lease_id = ?2 AND state = 'delivered'",
        (peer, lease),
    )?;
    Ok(())
}

/// Return the quote to count against the limit, once.
pub fn deliver(
    db: &Connection,
    peer: &str,
    receipt: &ShardReceipt,
    now: DateTime<Utc>,
) -> Result<Option<f64>> {
    db.query_row(
        "UPDATE borrowed_leases SET state = 'delivered', receipt = ?7, delivered_at = ?8
         WHERE peer = ?1 AND lease_id = ?2 AND member_id = ?3
           AND job_id = ?4 AND shard_index = ?5 AND runtime = ?6 AND state = 'held' AND expires_at > ?8
           AND NOT EXISTS (SELECT 1 FROM received_entries WHERE peer = ?1 AND lease_id = ?2)
         RETURNING quoted_ncu",
        params![
            peer,
            receipt.lease_id,
            receipt.worker.canonical_id(),
            receipt.job_id,
            receipt.shard_index,
            receipt.runtime,
            serde_json::to_string(receipt).map_err(corrupt)?,
            Millis(now)
        ],
        |row| row.get(0),
    )
    .optional()
}

/// Record only a verdict about a delivery of ours. The account can contain
/// other entries, for example if we were restored from an older backup.
pub fn decide(db: &Connection, peer: &str, entry: &AccountEntry) -> Result<Option<(String, f64)>> {
    let state = match entry.outcome {
        LeaseOutcome::Paid { .. } => "paid",
        LeaseOutcome::Unpaid { .. } => "unpaid",
        LeaseOutcome::Refuted { .. } => "refuted",
    };
    db.prepare_cached(
        "UPDATE borrowed_leases SET state = ?3
         WHERE peer = ?1 AND lease_id = ?2 AND state IN ('delivered', 'refused')
         RETURNING member_id, quoted_ncu",
    )?
    .query_row((peer, &entry.lease_id, state), |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
    .optional()
}
