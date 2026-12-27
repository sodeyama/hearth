//! What the working Guild has seen of a publication (RFC-0008 §7).

use chrono::{DateTime, Utc};
use hearth_client::api::{PublicationClaim, SignedManifest, VerifiedOutput};
use rusqlite::{Connection, OptionalExtension, Result, params};

use super::{Millis, corrupt, optional_time};

pub use super::PublicationState;

/// A publication and the version an operator saw before deciding.
#[derive(Debug, Clone)]
pub struct PeerPublication {
    pub peer: String,
    pub job_id: String,
    pub first_at: DateTime<Utc>,
    pub deadline: Option<DateTime<Utc>>,
    pub claim: Option<PublicationClaim>,
    pub reported_at: Option<DateTime<Utc>>,
    pub state: PublicationState,
    pub problem: Option<String>,
    pub version: u64,
}

pub fn jobs(db: &Connection, peer: &str) -> Result<Vec<String>> {
    db.prepare(
        "SELECT job_id FROM peer_publications
         WHERE peer = ?1 AND state IN ('pending', 'case') ORDER BY first_at, job_id",
    )?
    .query_map([peer], |row| row.get(0))?
    .collect()
}

pub fn get(db: &Connection, peer: &str, job: &str) -> Result<Option<PeerPublication>> {
    db.query_row(
        "SELECT * FROM peer_publications WHERE peer = ?1 AND job_id = ?2",
        (peer, job),
        |r| {
            let claim: Option<String> = r.get("claim")?;
            Ok(PeerPublication {
                peer: peer.to_owned(),
                job_id: job.to_owned(),
                first_at: r.get::<_, Millis>("first_at")?.0,
                deadline: optional_time(r, "deadline")?,
                claim: claim
                    .map(|s| serde_json::from_str(&s).map_err(corrupt))
                    .transpose()?,
                reported_at: optional_time(r, "reported_at")?,
                state: r.get("state")?,
                problem: r.get("problem")?,
                version: r.get::<_, i64>("version")?.cast_unsigned(),
            })
        },
    )
    .optional()
}

/// A repeated observation must leave an operator time to decide. A changed
/// list, report or decision must invalidate an answer already on the way.
pub fn save(db: &Connection, job: &PeerPublication) -> Result<()> {
    let claim = job
        .claim
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(corrupt)?;
    db.execute(
        "UPDATE peer_publications
         SET deadline = ?3, claim = ?4, reported_at = ?5, state = ?6, problem = ?7,
             version = version + (deadline IS NOT ?3 OR claim IS NOT ?4
                                   OR reported_at IS NOT ?5 OR state <> ?6)
         WHERE peer = ?1 AND job_id = ?2",
        params![
            job.peer,
            job.job_id,
            job.deadline.map(Millis),
            claim,
            job.reported_at.map(Millis),
            job.state,
            job.problem
        ],
    )?;
    Ok(())
}

pub fn keep(db: &Connection, job: &PeerPublication, parts: &[VerifiedOutput]) -> Result<()> {
    let mut add = db.prepare(
        "INSERT INTO peer_parts(peer, job_id, shard_index, sha256, size)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for part in parts {
        add.execute(params![
            job.peer,
            job.job_id,
            part.shard_index,
            part.sha256,
            part.size as u32
        ])?;
    }
    Ok(())
}

pub fn missing(db: &Connection, job: &PeerPublication) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM missing_peer_text WHERE peer = ?1 AND job_id = ?2)",
        (&job.peer, &job.job_id),
        |r| r.get(0),
    )
}

pub fn signed(db: &Connection, id: &str) -> Result<SignedManifest> {
    let saved: String = db.query_row(
        "SELECT signed FROM relay_jobs WHERE job_id = ?1",
        [id],
        |r| r.get(0),
    )?;
    serde_json::from_str(&saved).map_err(corrupt)
}

pub fn parts(db: &Connection, peer: &str, job: &str) -> Result<Vec<VerifiedOutput>> {
    db.prepare(
        "SELECT shard_index, sha256, size FROM peer_parts
         WHERE peer = ?1 AND job_id = ?2 ORDER BY shard_index",
    )?
    .query_map((peer, job), |r| {
        Ok(VerifiedOutput {
            shard_index: r.get(0)?,
            sha256: r.get(1)?,
            size: u64::from(r.get::<_, u32>(2)?),
        })
    })?
    .collect()
}
