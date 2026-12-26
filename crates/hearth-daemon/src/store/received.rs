//! Accounts signed by other Guilds (RFC-0008 §6.1).

use hearth_core::{AccountEntry, SignedAccount};
use rusqlite::{Connection, OptionalExtension, Result, params};

use super::corrupt;

/// The key and the signed account, without the entries.
pub fn latest(db: &Connection, peer: &str) -> Result<Option<(String, SignedAccount)>> {
    db.query_row(
        "SELECT public_key, account FROM received_accounts WHERE peer = ?1",
        [peer],
        |row| {
            let json: String = row.get(1)?;
            Ok((row.get(0)?, serde_json::from_str(&json).map_err(corrupt)?))
        },
    )
    .optional()
}

pub fn save(db: &Connection, key: &str, signed: &SignedAccount) -> Result<()> {
    debug_assert!(signed.entries.is_empty());
    db.execute(
        "INSERT INTO received_accounts (peer, public_key, account) VALUES (?1, ?2, ?3)
         ON CONFLICT (peer) DO UPDATE SET public_key = excluded.public_key,
                                         account = excluded.account",
        params![
            signed.debtor,
            key,
            serde_json::to_string(signed).map_err(corrupt)?
        ],
    )?;
    Ok(())
}

pub fn entry(db: &Connection, peer: &str, number: u64) -> Result<Option<AccountEntry>> {
    db.prepare_cached("SELECT entry FROM received_entries WHERE peer = ?1 AND number = ?2")?
        .query_row((peer, number.cast_signed()), |row| {
            let json: String = row.get(0)?;
            serde_json::from_str(&json).map_err(corrupt)
        })
        .optional()
}

pub fn matches(db: &Connection, peer: &str, entry: &AccountEntry) -> Result<bool> {
    db.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM received_entries
         WHERE peer = ?1 AND number = ?2 AND entry = ?3)",
    )?
    .query_row(
        params![
            peer,
            entry.number.cast_signed(),
            serde_json::to_string(entry).map_err(corrupt)?
        ],
        |row| row.get(0),
    )
}

/// False if this peer has already decided this lease.
pub fn append(db: &Connection, peer: &str, entry: &AccountEntry) -> Result<bool> {
    let json = serde_json::to_string(entry).map_err(corrupt)?;
    let inserted = db
        .prepare_cached(
            "INSERT INTO received_entries (peer, number, lease_id, entry)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (peer, lease_id) DO NOTHING",
        )?
        .execute(params![
            peer,
            entry.number.cast_signed(),
            entry.lease_id,
            json
        ])?;
    Ok(inserted == 1)
}
