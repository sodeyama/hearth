use super::*;
use crate::setup::store;
use std::fs;
use std::os::unix::{fs::MetadataExt, net::UnixDatagram};
use std::path::PathBuf;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS trial_claims(
    pool BLOB PRIMARY KEY, commitment TEXT NOT NULL, serial TEXT NOT NULL UNIQUE
) STRICT";

#[cfg(target_os = "linux")]
fn occupy(pool: Fingerprint) -> Result<UnixDatagram> {
    use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
    let name = format!("hearth/trial/gpu/v1/{}", hex::encode(pool));
    let addr = SocketAddr::from_abstract_name(name.as_bytes())?;
    UnixDatagram::bind_addr(&addr).map_err(|_| Fault::Conflict)
}

#[cfg(not(target_os = "linux"))]
fn occupy(_: Fingerprint) -> Result<UnixDatagram> {
    Err(Fault::Unavailable)
}

fn identity(path: &Path) -> Result<(u64, u64)> {
    let m = path.symlink_metadata()?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(Fault::Unavailable);
    }
    Ok((m.dev(), m.ino()))
}

#[must_use]
pub struct TrialClaim {
    _lock: UnixDatagram,
    terms: Reservation,
    scheduled: bool,
    book: PathBuf,
    book_id: (u64, u64),
    path: PathBuf,
    file_id: (u64, u64),
    db: Connection,
    serial: String,
}

impl Book {
    pub fn claim_trial(&mut self, directory: &Path, hold: &Hold) -> Result<TrialClaim> {
        let r = *hold.reservation();
        if !directory.is_absolute() || self.pool != r.pool {
            return Err(Fault::Unavailable);
        }
        let lock = occupy(r.pool.physical)?;
        let book_id = identity(&self.root.join("reservations.db"))?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let scheduled = schedule::enabled(&tx, self.pool)?;
        let fresh = tx.query_row(
            "SELECT count(*) FROM holds WHERE terms=?1 AND ticket=?2 AND epoch=?3
             AND attempt IS NULL AND unit IS NULL AND exit IS NULL AND returned IS NULL",
            params![encode(&r)?, &r.ticket, r.epoch],
            |row| row.get::<_, i64>(0),
        )?;
        if fresh != 1 || schedule::check(&tx, &r, Some(hold.shutdown))?.is_some() != scheduled {
            return Err(Fault::Conflict);
        }
        let path = private_database(directory, "trial-claims.db", true)?;
        let file_id = identity(&path)?;
        let db = connect(&path)?;
        let serial = store::id()?;
        db.execute_batch(TABLE)?;
        if db.execute(
            "INSERT INTO trial_claims VALUES(?1,?2,?3) ON CONFLICT DO NOTHING",
            params![r.pool.physical, r.commitment(), &serial],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        fs::File::open(directory)?.sync_all()?;
        tx.commit()?;
        Ok(TrialClaim {
            _lock: lock,
            terms: r,
            scheduled,
            book: self.root.clone(),
            book_id,
            path,
            file_id,
            db,
            serial,
        })
    }
}

impl TrialClaim {
    pub fn clear(&self, book: &mut Book) -> Result<()> {
        let r = self.terms;
        if book.pool != r.pool
            || book.root != self.book
            || identity(&book.root.join("reservations.db"))? != self.book_id
            || identity(&self.path)? != self.file_id
        {
            return Err(Fault::Unavailable);
        }
        let tx = book
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if schedule::enabled(&tx, book.pool)? != self.scheduled {
            return Err(Fault::Conflict);
        }
        let target = release::target(&tx, &r)?;
        let (proof, returned) = tx.query_row(
            "SELECT exit, returned FROM holds WHERE ticket=?1 AND terms=?2 AND epoch=?3
             AND NOT EXISTS(SELECT 1 FROM holds WHERE returned IS NULL)",
            params![&r.ticket, encode(&r)?, r.epoch],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        let receipt: Receipt = decode(&returned)?;
        if receipt.confirmation == [0; 32]
            || !release::exit_valid(&receipt.exit, &target)
            || encode(&receipt.exit)? != proof
            || encode(&receipt)? != returned
        {
            return Err(Fault::InvalidResponse);
        }
        if self.scheduled
            && tx.query_row(
                "SELECT count(*) FROM bookings WHERE ticket=?1 AND terms=?2 AND epoch=?3
             AND retired=1 AND receipt=?4 AND NOT EXISTS(SELECT 1 FROM bookings WHERE retired=0)",
                params![&r.ticket, encode(&r)?, r.epoch, returned],
                |row| row.get::<_, i64>(0),
            )? != 1
        {
            return Err(Fault::Conflict);
        }
        if self.db.execute(
            "DELETE FROM trial_claims WHERE pool=?1 AND commitment=?2 AND serial=?3",
            params![r.pool.physical, r.commitment(), &self.serial],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }
}
