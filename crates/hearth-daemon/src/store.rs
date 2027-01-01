//! SQLite schema and row mapping. No protocol decisions are made here.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use hearth_client::api::{Lease, LeaseRequest, PublicationClaim, ShardCounts};
use hearth_core::{
    Account, AccountEntry, AuditMethod, EscrowStatus, GuildAccount, Identity, JobManifest,
    MEMBERS_PER_AUDIT, OpennessEscrow, PeerRecord, Scorers, ShardReceipt, Standing,
};
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, Type, ValueRef};
use rusqlite::{Connection, OptionalExtension, Result, Row, TransactionBehavior, params};

pub(crate) mod borrowed;
pub(crate) mod devices;
pub(crate) mod displays;
pub(crate) mod introductions;
pub(crate) mod publications;
pub(crate) mod received;
pub(crate) mod relay;
pub(crate) mod reports;

/// Each entry takes the schema from the version of its index to the next one.
const MIGRATIONS: [&str; 49] = [
    include_str!("schema.sql"),
    include_str!("schema_v2.sql"),
    include_str!("schema_v3.sql"),
    include_str!("schema_v4.sql"),
    include_str!("schema_v5.sql"),
    include_str!("schema_v6.sql"),
    include_str!("schema_v7.sql"),
    include_str!("schema_v8.sql"),
    include_str!("schema_v9.sql"),
    include_str!("schema_v10.sql"),
    include_str!("schema_v11.sql"),
    include_str!("schema_v12.sql"),
    include_str!("schema_v13.sql"),
    include_str!("schema_v14.sql"),
    include_str!("schema_v15.sql"),
    include_str!("schema_v16.sql"),
    include_str!("schema_v17.sql"),
    include_str!("schema_v18.sql"),
    include_str!("schema_v19.sql"),
    include_str!("schema_v20.sql"),
    include_str!("schema_v21.sql"),
    include_str!("schema_v22.sql"),
    include_str!("schema_v23.sql"),
    include_str!("schema_v24.sql"),
    include_str!("schema_v25.sql"),
    include_str!("schema_v26.sql"),
    include_str!("schema_v27.sql"),
    include_str!("schema_v28.sql"),
    include_str!("schema_v29.sql"),
    include_str!("schema_v30.sql"),
    include_str!("schema_v31.sql"),
    include_str!("schema_v32.sql"),
    include_str!("schema_v33.sql"),
    include_str!("schema_v34.sql"),
    include_str!("schema_v35.sql"),
    include_str!("schema_v36.sql"),
    include_str!("schema_v37.sql"),
    include_str!("schema_v38.sql"),
    include_str!("schema_v39.sql"),
    include_str!("schema_v40.sql"),
    include_str!("schema_v41.sql"),
    include_str!("schema_v42.sql"),
    include_str!("schema_v43.sql"),
    include_str!("schema_v44.sql"),
    include_str!("schema_v45.sql"),
    include_str!("schema_v46.sql"),
    include_str!("schema_v47.sql"),
    include_str!("schema_v48.sql"),
    include_str!("schema_v49.sql"),
];

pub const GUILD_SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

/// Open the database, creating the schema on first use.
pub fn open(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", true)?;

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: u32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let Some(pending) = MIGRATIONS.get(version as usize..) else {
        return Err(rusqlite::Error::ToSqlConversionFailure(
            format!("database schema {version} is newer than this hearthd").into(),
        ));
    };
    for migration in pending {
        tx.execute_batch(migration)?;
    }
    tx.pragma_update(None, "user_version", GUILD_SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(conn)
}

/// Enum stored as text.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($variant),+ }

        impl ToSql for $name {
            fn to_sql(&self) -> Result<ToSqlOutput<'_>> {
                Ok(match self { $(Self::$variant => $text),+ }.into())
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                match value.as_str()? {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(FromSqlError::InvalidType),
                }
            }
        }
    };
}

text_enum! {
    /// A publication case is separate from cases about a worker's results.
    PublicationState {
        Pending = "pending",
        Confirmed = "confirmed",
        Case = "case",
        Dismissed = "dismissed",
    }
}

text_enum! {
    /// What a shard is waiting for, or how it ended.
    Phase {
        Primary = "primary",
        Audit = "audit",
        TieBreak = "tie_break",
        Verified = "verified",
        Failed = "failed",
    }
}

text_enum! {
    LeaseState {
        Active = "active",
        Submitted = "submitted",
        Paid = "paid",
        Outvoted = "outvoted",
        Unpaid = "unpaid",
        Lapsed = "lapsed",
        Released = "released",
    }
}

/// UTC time stored as Unix milliseconds.
struct Millis(DateTime<Utc>);

impl ToSql for Millis {
    fn to_sql(&self) -> Result<ToSqlOutput<'_>> {
        Ok(self.0.timestamp_millis().into())
    }
}

impl FromSql for Millis {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let millis = value.as_i64()?;
        DateTime::from_timestamp_millis(millis)
            .map(Self)
            .ok_or(FromSqlError::OutOfRange(millis))
    }
}

fn time(row: &Row<'_>, column: &str) -> Result<DateTime<Utc>> {
    row.get::<_, Millis>(column).map(|millis| millis.0)
}

fn optional_time(row: &Row<'_>, column: &str) -> Result<Option<DateTime<Utc>>> {
    let millis: Option<Millis> = row.get(column)?;
    Ok(millis.map(|millis| millis.0))
}

fn corrupt(err: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(err))
}

/// A Guild member with their credit and track record.
#[derive(Debug, Clone)]
pub struct Member {
    pub identity: Identity,
    pub account: Account,
    /// Verdicts that they lost and no operator has looked at yet.
    pub open_cases: u32,
}

impl Member {
    pub fn standing(&self) -> Standing {
        Standing::of(self.open_cases)
    }

    fn from_row(row: &Row<'_>) -> Result<Self> {
        let id: String = row.get("id")?;
        let handle: String = row.get("handle")?;
        let guild = id
            .strip_prefix(&handle)
            .and_then(|rest| rest.strip_prefix('@'))
            .ok_or(FromSqlError::InvalidType)?
            .to_string();
        Ok(Self {
            identity: Identity::new(handle, guild, row.get::<_, String>("public_key")?),
            account: Account {
                ncu: row.get("ncu")?,
                updated_at: time(row, "updated_at")?,
                suspended: row.get("suspended")?,
            },
            open_cases: row.get("open_cases")?,
        })
    }
}

pub fn insert_member(conn: &Connection, member: &Member) -> Result<()> {
    conn.execute(
        "INSERT INTO members (id, handle, public_key, ncu, updated_at, suspended, open_cases)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            member.identity.canonical_id(),
            member.identity.handle,
            member.identity.public_key,
            member.account.ncu,
            Millis(member.account.updated_at),
            member.account.suspended,
            member.open_cases,
        ],
    )?;
    Ok(())
}

pub fn save_member(conn: &Connection, member: &Member) -> Result<()> {
    conn.execute(
        "UPDATE members SET ncu = ?2, updated_at = ?3, suspended = ?4, open_cases = ?5
         WHERE id = ?1",
        params![
            member.identity.canonical_id(),
            member.account.ncu,
            Millis(member.account.updated_at),
            member.account.suspended,
            member.open_cases,
        ],
    )?;
    Ok(())
}

pub fn member(conn: &Connection, id: &str) -> Result<Option<Member>> {
    conn.prepare_cached("SELECT * FROM members WHERE id = ?1")?
        .query_row([id], Member::from_row)
        .optional()
}

pub fn members(conn: &Connection) -> Result<Vec<Member>> {
    conn.prepare("SELECT * FROM members ORDER BY id")?
        .query_map([], Member::from_row)?
        .collect()
}

/// Whether a member has the handle or the key of this identity. Case makes no difference
/// to GitHub.
pub fn is_like_a_member(conn: &Connection, identity: &Identity) -> Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM members
                        WHERE handle = ?1 COLLATE NOCASE OR public_key = ?2)
             OR EXISTS(SELECT 1 FROM owner_devices WHERE device_key=?2)
             OR EXISTS(SELECT 1 FROM display_grants WHERE viewer_key=?2)",
    )?
    .query_row([&identity.handle, &identity.public_key], |row| row.get(0))
}

/// Remember that a member could run these runtimes and primitives. A small machine does
/// not hide a larger one that asked after `since`.
pub fn save_offer(
    conn: &Connection,
    member_id: &str,
    offer: &LeaseRequest,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<()> {
    let mut insert = conn.prepare_cached(
        "INSERT INTO offers (runtime, primitive, member_id, vram_gb, asked_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT DO UPDATE SET vram_gb = excluded.vram_gb, asked_at = excluded.asked_at
         WHERE vram_gb <= excluded.vram_gb OR asked_at <= ?6 OR asked_at > ?5",
    )?;
    for runtime in &offer.runtimes {
        for primitive in &offer.primitives {
            let (primitive, vram_gb) = (primitive.as_str(), offer.vram_gb);
            let (now, since) = (Millis(now), Millis(since));
            insert.execute(params![runtime, primitive, member_id, vram_gb, now, since])?;
        }
    }
    Ok(())
}

/// For each runtime and primitive, the members without an open case who offered them
/// after `since`, and their memory.
pub type Offers = HashMap<String, HashMap<String, Vec<(String, u32)>>>;

pub fn offers(conn: &Connection, since: DateTime<Utc>, now: DateTime<Utc>) -> Result<Offers> {
    let mut query = conn.prepare_cached(
        "SELECT runtime, primitive, member_id, vram_gb
         FROM offers JOIN members ON members.id = member_id
         WHERE open_cases = 0 AND asked_at > ?1 AND asked_at <= ?2",
    )?;
    let mut rows = query.query([Millis(since), Millis(now)])?;
    let mut offers = Offers::new();
    while let Some(row) = rows.next()? {
        let by_primitive = offers.entry(row.get(0)?).or_default();
        let members: &mut Vec<_> = by_primitive.entry(row.get(1)?).or_default();
        members.push((row.get(2)?, row.get(3)?));
    }
    Ok(offers)
}

/// NCU that a requester has set aside for undecided leases.
pub fn reserved_ncu(conn: &Connection, requester_id: &str) -> Result<f64> {
    conn.prepare_cached(
        "SELECT COALESCE(SUM(leases.reserved_ncu), 0.0)
         FROM leases JOIN jobs ON jobs.id = leases.job_id
         WHERE jobs.requester_id = ?1 AND leases.state IN ('active', 'submitted')",
    )?
    .query_row([requester_id], |row| row.get(0))
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: String,
    pub requester_id: String,
    pub manifest: JobManifest,
    pub submitted_at: DateTime<Utc>,
    pub cancelled: bool,
    pub closed_at: Option<DateTime<Utc>>,
    pub artifact_sha256: Option<String>,
}

impl Job {
    /// Whether other Guilds may take shards of it.
    pub fn is_shared(&self) -> bool {
        self.manifest.scheduling.peers && !self.cancelled
    }

    fn from_row(row: &Row<'_>) -> Result<Self> {
        let manifest: String = row.get("manifest")?;
        Ok(Self {
            id: row.get("id")?,
            requester_id: row.get("requester_id")?,
            // Validated on submission; rules may have tightened since.
            manifest: stored_manifest(&manifest).map_err(corrupt)?,
            submitted_at: time(row, "submitted_at")?,
            cancelled: row.get("cancelled")?,
            closed_at: optional_time(row, "closed_at")?,
            artifact_sha256: row.get("artifact_sha256")?,
        })
    }
}

/// Read a manifest that an earlier version may have accepted.
fn stored_manifest(text: &str) -> std::result::Result<JobManifest, toml::de::Error> {
    let mut manifest: toml::Table = toml::from_str(text)?;
    if let Some(toml::Value::Table(scheduling)) = manifest.get_mut("scheduling") {
        scheduling.remove("tolerance"); // Replaced by `audit` in RFC-0006.
    }
    manifest.try_into()
}

/// Add a job and its shards. Returns `false` if the job already exists.
pub fn insert_job(
    conn: &Connection,
    job: &Job,
    manifest_text: &str,
    signature: &str,
) -> Result<bool> {
    let added = conn.execute(
        "INSERT INTO jobs (id, requester_id, manifest, signature, submitted_at)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
        params![
            job.id,
            job.requester_id,
            manifest_text,
            signature,
            Millis(job.submitted_at),
        ],
    )?;
    if added == 0 {
        return Ok(false);
    }
    let mut insert =
        conn.prepare("INSERT INTO shards (job_id, shard_index, phase) VALUES (?1, ?2, 'primary')")?;
    for index in 0..job.manifest.shard_count() {
        insert.execute(params![job.id, index])?;
    }
    Ok(true)
}

/// Store the expected answer of every dataset item of a job, in order.
pub fn insert_answers(conn: &Connection, job_id: &str, answers: &[f64]) -> Result<()> {
    let mut insert =
        conn.prepare("INSERT INTO answers (job_id, item, answer) VALUES (?1, ?2, ?3)")?;
    for (item, answer) in (0_u32..).zip(answers) {
        insert.execute(params![job_id, item, answer])?;
    }
    Ok(())
}

pub fn answers(conn: &Connection, job_id: &str, items: &Range<u32>) -> Result<Vec<f64>> {
    conn.prepare_cached(
        "SELECT answer FROM answers WHERE job_id = ?1 AND item >= ?2 AND item < ?3 ORDER BY item",
    )?
    .query_map(params![job_id, items.start, items.end], |row| row.get(0))?
    .collect()
}

pub fn job(conn: &Connection, id: &str) -> Result<Option<Job>> {
    conn.prepare_cached("SELECT * FROM jobs WHERE id = ?1")?
        .query_row([id], Job::from_row)
        .optional()
}

/// The manifest exactly as submitted, and the signature of the requester.
pub fn signed_manifest(conn: &Connection, job_id: &str) -> Result<(String, String)> {
    conn.prepare_cached("SELECT manifest, signature FROM jobs WHERE id = ?1")?
        .query_row([job_id], |row| Ok((row.get(0)?, row.get(1)?)))
}

/// All jobs, newest first.
pub fn jobs(conn: &Connection) -> Result<Vec<Job>> {
    conn.prepare("SELECT * FROM jobs ORDER BY submitted_at DESC, id")?
        .query_map([], Job::from_row)?
        .collect()
}

/// Jobs that may still hand out leases. A cancelled one has no shard left that nobody
/// ran, but there can be results to look at.
pub fn leasable_jobs(conn: &Connection) -> Result<Vec<Job>> {
    conn.prepare_cached("SELECT * FROM jobs WHERE closed_at IS NULL")?
        .query_map([], Job::from_row)?
        .collect()
}

/// A peer may only take jobs it has checked. Do not load the other manifests.
pub fn requested_jobs(conn: &Connection, ids: &[String]) -> Result<Vec<Job>> {
    let ids = serde_json::to_string(ids).map_err(corrupt)?;
    conn.prepare_cached(
        "SELECT * FROM jobs WHERE id IN (SELECT value FROM json_each(?1)) AND closed_at IS NULL",
    )?
    .query_map([ids], Job::from_row)?
    .collect()
}

pub fn mark_cancelled(conn: &Connection, job_id: &str) -> Result<()> {
    conn.execute("UPDATE jobs SET cancelled = 1 WHERE id = ?1", [job_id])?;
    Ok(())
}

/// Close a job unless it is closed already or still has undecided shards.
pub fn close_if_decided(conn: &Connection, job_id: &str, now: DateTime<Utc>) -> Result<bool> {
    let closed = conn
        .prepare_cached(
            "UPDATE jobs SET closed_at = ?2 WHERE id = ?1 AND closed_at IS NULL
             AND NOT EXISTS (SELECT 1 FROM shards WHERE job_id = ?1
                             AND phase IN ('primary', 'audit', 'tie_break'))",
        )?
        .execute(params![job_id, Millis(now)])?;
    Ok(closed == 1)
}

/// Closed jobs whose artifact digest has not been computed yet.
pub fn jobs_awaiting_artifact(conn: &Connection) -> Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT id FROM jobs WHERE closed_at IS NOT NULL AND artifact_sha256 IS NULL
         AND EXISTS (SELECT 1 FROM shards WHERE job_id = jobs.id AND phase = 'verified')",
    )?
    .query_map([], |row| row.get(0))?
    .collect()
}

/// Record the artifact digest. Returns `false` if it was already recorded.
pub fn set_artifact(conn: &Connection, job_id: &str, sha256: &str) -> Result<bool> {
    let updated = conn.execute(
        "UPDATE jobs SET artifact_sha256 = ?2 WHERE id = ?1 AND artifact_sha256 IS NULL",
        [job_id, sha256],
    )?;
    Ok(updated == 1)
}

/// Digests of verified outputs in shard order.
pub fn verified_outputs(conn: &Connection, job_id: &str) -> Result<Vec<String>> {
    Ok(verified_shards(conn, job_id)?
        .into_iter()
        .map(|(_, digest)| digest)
        .collect())
}

pub fn verified_shards(conn: &Connection, job_id: &str) -> Result<Vec<(u32, String)>> {
    conn.prepare_cached(
        "SELECT shard_index, output_sha256 FROM shards WHERE job_id = ?1 AND phase = 'verified'
         ORDER BY shard_index",
    )?
    .query_map([job_id], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

pub fn shard_counts(conn: &Connection, job_id: &str) -> Result<ShardCounts> {
    conn.prepare_cached(
        "SELECT COUNT(*),
                COALESCE(SUM(phase IN ('primary', 'audit', 'tie_break')), 0),
                COALESCE(SUM(phase = 'verified'), 0),
                COALESCE(SUM(phase = 'verified' AND audited), 0),
                COALESCE(SUM(phase = 'failed'), 0),
                COALESCE(SUM(doubtful), 0)
         FROM shards WHERE job_id = ?1",
    )?
    .query_row([job_id], |row| {
        Ok(ShardCounts {
            total: row.get(0)?,
            open: row.get(1)?,
            verified: row.get(2)?,
            audited: row.get(3)?,
            failed: row.get(4)?,
            doubtful: row.get(5)?,
        })
    })
}

/// Identifies a shard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardRef {
    pub job_id: String,
    pub index: u32,
}

#[derive(Debug, Clone)]
pub struct Shard {
    pub at: ShardRef,
    pub phase: Phase,
    pub failed_attempts: u32,
    pub required_runtime: Option<String>,
    /// Places of the completions that the current audit scores. `None` means all.
    pub to_score: Option<Vec<u32>>,
}

impl Shard {
    fn from_row(row: &Row<'_>) -> Result<Self> {
        Ok(Self {
            at: ShardRef {
                job_id: row.get("job_id")?,
                index: row.get("shard_index")?,
            },
            phase: row.get("phase")?,
            failed_attempts: row.get("failed_attempts")?,
            required_runtime: row.get("required_runtime")?,
            to_score: row
                .get::<_, Option<String>>("to_score")?
                .map(|places| serde_json::from_str(&places).map_err(corrupt))
                .transpose()?,
        })
    }
}

pub fn shard(conn: &Connection, at: &ShardRef) -> Result<Shard> {
    conn.prepare_cached("SELECT * FROM shards WHERE job_id = ?1 AND shard_index = ?2")?
        .query_row(params![at.job_id, at.index], Shard::from_row)
}

/// Who asks for a shard.
pub struct Candidate<'a> {
    /// See [`LeaseRow::holder`].
    pub holder: &'a str,
    /// Set for a member, because they may have had a shard for another Guild before. A peer
    /// could give any name, and keep the workers of another one away with it.
    pub member: Option<&'a Identity>,
    /// Whether they have no open case.
    pub is_trusted: bool,
    /// Whether they get texts to score.
    pub may_score: bool,
    /// For a peer, the members who could score the shards of this job, see
    /// [`MEMBERS_PER_AUDIT`].
    pub judges: Option<Vec<&'a str>>,
}

macro_rules! excluded_judges {
    ($judges:literal) => {
        concat!(
            "SELECT COUNT(DISTINCT judge.id)
               FROM leases AS done
               JOIN members AS judge
                 ON (done.worker_key IS NULL AND judge.id = done.holder)
                  OR (done.worker_key IS NOT NULL AND (
                         judge.public_key = done.worker_key
                      OR judge.handle = substr(done.worker_id, 1,
                             instr(done.worker_id, '@') - 1) COLLATE NOCASE))
              WHERE done.job_id = shards.job_id
                AND done.shard_index = shards.shard_index
                AND (done.state = 'outvoted'
                     OR (done.scoring AND done.state IN ('released', 'lapsed'))
                     OR (NOT done.scoring AND done.state = 'submitted'))
                AND judge.id IN (SELECT value FROM json_each(",
            $judges,
            "))"
        )
    };
}

pub(crate) fn excluded_for_shard(db: &Connection, at: &ShardRef, judges: &[&str]) -> Result<usize> {
    let members = serde_json::to_string(judges).map_err(corrupt)?;
    db.query_row(
        concat!(
            "SELECT (",
            excluded_judges!("?3"),
            ") FROM shards WHERE job_id=?1 AND shard_index=?2"
        ),
        params![at.job_id, at.index, members],
        |row| usize::try_from(row.get::<_, i64>(0)?).map_err(corrupt),
    )
}

/// Next shard of a job that a candidate may run with one of `runtimes`.
///
/// Results that wait for a verdict on another one (see [`waiting_results`]) are left
/// alone. Audits and tie-breaks come first. They exclude the requester and anyone who
/// already submitted a result for this text, except for its writer when it is their turn
/// to score it. Whoever gave up scoring a shard, or was wrong about it, gets no second try.
/// All of this still holds for a member who had the shard for another Guild.
///
/// If a result was dropped because nobody looked at it, its worker leaves the shard to
/// others while they have an open case. A peer does so in any case if members did not agree
/// about its text. Whoever was to score that text may have read it, so they do not write
/// the next one, but they may score it.
///
/// A peer only scores the texts of members, when it is the turn of peers. It gets no
/// shard that too few members could score: some of `judges` may have had their try at this
/// one, or have written the text.
///
/// Among first executions, those that failed least often come first, so a few
/// shards that nobody can run do not hold up the rest. Whoever gave up a shard
/// twice, and once after `since`, leaves running it to others.
pub fn next_shard(
    conn: &Connection,
    job: &Job,
    candidate: &Candidate<'_>,
    runtimes: &[&str],
    since: DateTime<Utc>,
) -> Result<Option<Shard>> {
    let runtimes = serde_json::to_string(runtimes).map_err(corrupt)?;
    let judges = candidate.judges.as_ref().map(serde_json::to_string);
    let judges = judges.transpose().map_err(corrupt)?;
    // How many of them may be out of the question for a shard.
    let mut to_spare = 0;
    if let Some(judges) = &candidate.judges {
        let Some(more) = judges.len().checked_sub(MEMBERS_PER_AUDIT) else {
            return Ok(None);
        };
        to_spare = more as u32;
    }
    conn.prepare_cached(concat!(
        "SELECT * FROM shards
         WHERE job_id = ?1
           AND phase IN ('primary', 'audit', 'tie_break')
           AND (phase = 'primary' OR ?2 <> ?3)
           AND (required_runtime IS NULL
                OR required_runtime IN (SELECT value FROM json_each(?4)))
           AND NOT EXISTS (
               SELECT 1 FROM leases
               WHERE leases.job_id = shards.job_id
                 AND leases.shard_index = shards.shard_index
                 AND leases.state = 'active')
           AND NOT (phase = 'primary' AND EXISTS (
               SELECT 1 FROM leases
               WHERE leases.job_id = shards.job_id
                 AND leases.shard_index = shards.shard_index
                 AND leases.state = 'submitted'))
           AND NOT EXISTS (
               SELECT 1 FROM leases AS own
               WHERE own.job_id = shards.job_id
                 AND own.shard_index = shards.shard_index
                 AND (own.holder = ?2 OR own.worker_key = ?11
                      OR substr(own.worker_id, 1, length(?12)) = ?12 COLLATE NOCASE)
                 AND (own.state = 'outvoted'
                      OR (own.state = 'unpaid' AND ?7)
                      OR (own.contradicted AND shards.phase = 'primary')
                      OR (own.scoring AND own.state IN ('submitted', 'released', 'lapsed')
                          AND shards.phase <> 'primary')
                      OR (own.scoring AND shards.phase = 'primary' AND EXISTS (
                          SELECT 1 FROM leases AS dropped
                          WHERE dropped.job_id = shards.job_id
                            AND dropped.shard_index = shards.shard_index
                            AND dropped.output_sha256 = own.output_sha256
                            AND dropped.state = 'unpaid' AND NOT dropped.scoring))
                      OR (own.state = 'submitted' AND NOT own.scoring
                          AND NOT shards.writer_may_score)))
           AND (phase = 'primary' OR ?8)
           AND (?9 IS NULL OR ((phase = 'primary' OR peers_may_score) AND ?10 >= (",
        excluded_judges!("?9"),
        ")))
           AND ((?6 AND phase <> 'primary') OR NOT (
               SELECT COUNT(*) >= 2 AND MAX(own.expires_at) > ?5 FROM leases AS own
               WHERE own.job_id = shards.job_id
                 AND own.shard_index = shards.shard_index
                 AND own.holder = ?2
                 AND NOT own.scoring AND own.state IN ('released', 'lapsed')))
         ORDER BY phase = 'primary',
                  CASE phase WHEN 'primary' THEN failed_attempts END,
                  shard_index
         LIMIT 1"
    ))?
    .query_row(
        params![
            job.id,
            candidate.holder,
            job.requester_id,
            runtimes,
            Millis(since),
            job.manifest.scheduling.audit == AuditMethod::Likelihood,
            !candidate.is_trusted,
            candidate.may_score,
            judges,
            to_spare,
            candidate.member.map(|member| &member.public_key),
            candidate.member.map(|member| format!("{}@", member.handle)),
        ],
        Shard::from_row,
    )
    .optional()
}

/// Wait for a second or third opinion until `window_ends_at`.
pub fn await_opinion(
    conn: &Connection,
    at: &ShardRef,
    phase: Phase,
    next: Scorers,
    required_runtime: Option<&str>,
    window_ends_at: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE shards SET phase = ?3, required_runtime = ?4, window_ends_at = ?5,
             writer_may_score = ?6, peers_may_score = ?7
         WHERE job_id = ?1 AND shard_index = ?2",
        params![
            at.job_id,
            at.index,
            phase,
            required_runtime,
            Millis(window_ends_at),
            next.writer,
            next.peers,
        ],
    )?;
    Ok(())
}

/// Decide which completions of the primary output the audit scores.
pub fn set_completions_to_score(conn: &Connection, at: &ShardRef, places: &[u32]) -> Result<()> {
    conn.execute(
        "UPDATE shards SET to_score = ?3 WHERE job_id = ?1 AND shard_index = ?2",
        params![
            at.job_id,
            at.index,
            serde_json::to_string(places).map_err(corrupt)?
        ],
    )?;
    Ok(())
}

pub fn verify_shard(
    conn: &Connection,
    at: &ShardRef,
    output_sha256: &str,
    audited: bool,
) -> Result<()> {
    conn.execute(
        "UPDATE shards SET phase = 'verified', output_sha256 = ?3, audited = ?4
         WHERE job_id = ?1 AND shard_index = ?2",
        params![at.job_id, at.index, output_sha256, audited],
    )?;
    Ok(())
}

/// Forget the results so far and wait for somebody to run the shard again.
pub fn restart_shard(conn: &Connection, at: &ShardRef) -> Result<()> {
    conn.execute(
        "UPDATE shards SET phase = 'primary', required_runtime = NULL, window_ends_at = NULL
         WHERE job_id = ?1 AND shard_index = ?2",
        params![at.job_id, at.index],
    )?;
    Ok(())
}

pub fn fail_shard(conn: &Connection, at: &ShardRef) -> Result<()> {
    conn.execute(
        "UPDATE shards SET phase = 'failed' WHERE job_id = ?1 AND shard_index = ?2",
        params![at.job_id, at.index],
    )?;
    Ok(())
}

pub fn set_failed_attempts(conn: &Connection, at: &ShardRef, attempts: u32) -> Result<()> {
    conn.execute(
        "UPDATE shards SET failed_attempts = ?3 WHERE job_id = ?1 AND shard_index = ?2",
        params![at.job_id, at.index, attempts],
    )?;
    Ok(())
}

/// Drop the shards of a cancelled job that nobody runs or has run.
pub fn drop_idle_shards(conn: &Connection, job_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE shards SET phase = 'failed'
         WHERE job_id = ?1 AND phase = 'primary' AND NOT EXISTS (
             SELECT 1 FROM leases WHERE leases.job_id = shards.job_id
             AND leases.shard_index = shards.shard_index
             AND leases.state IN ('active', 'submitted'))",
        [job_id],
    )?;
    Ok(())
}

/// Shards of a job that wait for a second or third opinion.
pub fn shards_under_audit(conn: &Connection, job_id: &str) -> Result<Vec<ShardRef>> {
    conn.prepare("SELECT * FROM shards WHERE job_id = ?1 AND phase IN ('audit', 'tie_break')")?
        .query_map([job_id], |row| Ok(Shard::from_row(row)?.at))?
        .collect()
}

/// Stop waiting for further opinions on a shard at `end`.
pub fn end_window(conn: &Connection, at: &ShardRef, end: DateTime<Utc>) -> Result<()> {
    conn.prepare_cached(
        "UPDATE shards SET window_ends_at = ?3
         WHERE job_id = ?1 AND shard_index = ?2",
    )?
    .execute(params![at.job_id, at.index, Millis(end)])?;
    Ok(())
}

/// Shards whose audit or tie-break window ended with nobody working on them.
pub fn shards_past_window(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<Shard>> {
    conn.prepare_cached(
        "SELECT * FROM shards
         WHERE phase IN ('audit', 'tie_break') AND window_ends_at <= ?1
           AND NOT EXISTS (
               SELECT 1 FROM leases WHERE leases.job_id = shards.job_id
               AND leases.shard_index = shards.shard_index AND leases.state = 'active')",
    )?
    .query_map([Millis(now)], Shard::from_row)?
    .collect()
}

#[derive(Debug, Clone)]
pub struct LeaseRow {
    pub id: String,
    pub at: ShardRef,
    pub worker_id: String,
    /// Whom the lease counts for: the worker, or the domain of their Guild if it is a
    /// peer. All members of a peer count as one (RFC-0008 §2).
    pub holder: String,
    /// The key of a worker from a peer.
    pub worker_key: Option<String>,
    /// The limit promised at grant time. Older leases use the current policy.
    pub max_output_bytes: Option<u32>,
    pub runtime: String,
    pub quoted_ncu: f64,
    /// Set aside by the requester until the lease is decided.
    pub reserved_ncu: f64,
    pub granted_at: DateTime<Utc>,
    /// When the lease ends, or when it did.
    pub expires_at: DateTime<Utc>,
    pub state: LeaseState,
    /// Whether the task is to score `output_sha256` instead of producing it.
    pub scoring: bool,
    pub output_sha256: Option<String>,
    pub receipt: Option<ShardReceipt>,
    /// Whether this score no longer helps to decide (RFC-0008 §5.1).
    pub set_aside: bool,
}

impl LeaseRow {
    pub fn is_from_peer(&self) -> bool {
        self.worker_key.is_some()
    }

    /// The worker, if they are a member of a peer.
    pub fn foreign_worker(&self) -> Option<Identity> {
        let key = self.worker_key.as_ref()?;
        let handle = self.worker_id.strip_suffix(&self.holder)?;
        Some(Identity::new(handle.strip_suffix('@')?, &self.holder, key))
    }

    fn from_row(row: &Row<'_>) -> Result<Self> {
        let receipt: Option<String> = row.get("receipt")?;
        Ok(Self {
            id: row.get("id")?,
            at: ShardRef {
                job_id: row.get("job_id")?,
                index: row.get("shard_index")?,
            },
            worker_id: row.get("worker_id")?,
            holder: row.get("holder")?,
            worker_key: row.get("worker_key")?,
            max_output_bytes: row.get("max_output_bytes")?,
            runtime: row.get("runtime")?,
            quoted_ncu: row.get("quoted_ncu")?,
            reserved_ncu: row.get("reserved_ncu")?,
            granted_at: time(row, "granted_at")?,
            expires_at: time(row, "expires_at")?,
            state: row.get("state")?,
            scoring: row.get("scoring")?,
            output_sha256: row.get("output_sha256")?,
            receipt: receipt
                .map(|text| serde_json::from_str(&text))
                .transpose()
                .map_err(corrupt)?,
            set_aside: row.get("set_aside")?,
        })
    }
}

pub fn insert_lease(conn: &Connection, lease: &LeaseRow) -> Result<()> {
    conn.execute(
        "INSERT INTO leases (id, job_id, shard_index, worker_id, holder, worker_key, runtime,
                             quoted_ncu, reserved_ncu, granted_at, expires_at, state,
                             scoring, output_sha256, max_output_bytes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            lease.id,
            lease.at.job_id,
            lease.at.index,
            lease.worker_id,
            lease.holder,
            lease.worker_key,
            lease.runtime,
            lease.quoted_ncu,
            lease.reserved_ncu,
            Millis(lease.granted_at),
            Millis(lease.expires_at),
            lease.state,
            lease.scoring,
            lease.output_sha256,
            lease.max_output_bytes,
        ],
    )?;
    Ok(())
}

/// Only the promised size is needed before reading an upload.
pub fn output_limit(conn: &Connection, holder: &str, id: &str) -> Result<Option<u32>> {
    conn.prepare_cached(
        "SELECT max_output_bytes FROM leases WHERE id = ?1 AND holder = ?2 AND state = 'active'
         UNION ALL SELECT r.max_output_bytes FROM relays r JOIN borrowed_leases b USING (peer, lease_id)
         WHERE r.lease_id = ?1 AND b.member_id = ?2 AND b.state = 'held'",
    )?
    .query_row([id, holder], |row| row.get(0))
    .optional()
    .map(Option::flatten)
}

pub fn lease(conn: &Connection, id: &str) -> Result<Option<LeaseRow>> {
    conn.prepare_cached("SELECT * FROM leases WHERE id = ?1")?
        .query_row([id], LeaseRow::from_row)
        .optional()
}

/// Remember a request. Returns `false` if it is known already.
pub fn insert_request(conn: &Connection, sha256: &str, signed_at: DateTime<Utc>) -> Result<bool> {
    let added = conn
        .prepare_cached("INSERT OR IGNORE INTO requests (sha256, signed_at) VALUES (?1, ?2)")?
        .execute(params![sha256, Millis(signed_at)])?;
    Ok(added == 1)
}

/// Remember a request that this member sent too early.
pub fn insert_early_request(
    conn: &Connection,
    sha256: &str,
    signed_at: DateTime<Utc>,
    member_id: &str,
) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO requests (sha256, signed_at, early_from) VALUES (?1, ?2, ?3)",
        params![sha256, Millis(signed_at), member_id],
    )?;
    Ok(())
}

pub fn early_requests_of(conn: &Connection, member_id: &str) -> Result<u32> {
    let count = "SELECT COUNT(*) FROM requests WHERE early_from = ?1";
    conn.query_row(count, [member_id], |row| row.get(0))
}

/// Forget requests that were signed before `before`.
pub fn forget_requests(conn: &Connection, before: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "DELETE FROM requests WHERE signed_at < ?1",
        [Millis(before)],
    )?;
    Ok(())
}

/// Remember which lease a request got, if any.
pub fn set_answer(conn: &Connection, request_sha256: &str, lease: Option<&Lease>) -> Result<()> {
    let json = serde_json::to_string(&lease)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(err.into()))?;
    conn.prepare_cached("UPDATE requests SET lease = ?2 WHERE sha256 = ?1")?
        .execute(params![request_sha256, json])?;
    Ok(())
}

/// The lease that a known request got, if any. The outer `None` means that the broker
/// refused.
pub fn answer(conn: &Connection, request_sha256: &str) -> Result<Option<Option<Lease>>> {
    let json: Option<String> = conn
        .prepare_cached("SELECT lease FROM requests WHERE sha256 = ?1")?
        .query_row([request_sha256], |row| row.get(0))?;
    json.map(|json| serde_json::from_str(&json).map_err(corrupt))
        .transpose()
}

pub fn active_leases_of(conn: &Connection, holder: &str) -> Result<u32> {
    conn.prepare_cached(
        "SELECT (SELECT COUNT(*) FROM leases WHERE holder = ?1 AND state = 'active')
            + (SELECT COUNT(*) FROM borrowed_leases WHERE member_id = ?1 AND state = 'held')
            + (SELECT COUNT(*) FROM managed_attempts WHERE owner = ?1 AND returned_ms IS NULL)
            + (SELECT COUNT(*) FROM scoped_bids WHERE writer = ?1 AND returned_ms IS NULL)",
    )?
    .query_row([holder], |row| row.get(0))
}

/// Leases that are running or wait for a verdict.
pub fn open_leases_of(conn: &Connection, holder: &str) -> Result<u32> {
    conn.prepare_cached(
        "SELECT COUNT(*) FROM leases WHERE holder = ?1 AND state IN ('active', 'submitted')",
    )?
    .query_row([holder], |row| row.get(0))
}

/// How many more executions of a job's shards a holder gave up than they finished,
/// in leases that ended after `since`.
///
/// Scores do not count: a worker may lack the memory to score what they can write,
/// and nobody is asked twice for one.
pub fn unfinished_executions(
    conn: &Connection,
    job_id: &str,
    holder: &str,
    since: DateTime<Utc>,
) -> Result<i64> {
    conn.prepare_cached(
        "SELECT COALESCE(SUM(iif(state IN ('released', 'lapsed'), 1, -1)), 0) FROM leases
         WHERE job_id = ?1 AND holder = ?2 AND NOT scoring AND expires_at > ?3
           AND state IN ('released', 'lapsed', 'submitted', 'paid', 'unpaid')",
    )?
    .query_row(params![job_id, holder, Millis(since)], |row| row.get(0))
}

/// The requesters of whose texts a holder gave up at least `most` more than they scored, in
/// leases that ended after `since`.
pub fn let_down(
    conn: &Connection,
    holder: &str,
    most: u32,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<HashSet<String>> {
    conn.prepare_cached(
        "SELECT requester_id FROM leases JOIN jobs ON jobs.id = leases.job_id
         WHERE holder = ?1 AND scoring AND expires_at > ?2 AND expires_at <= ?3
           AND state IN ('released', 'lapsed', 'submitted', 'paid', 'unpaid')
         GROUP BY requester_id
         HAVING SUM(iif(state IN ('released', 'lapsed'), 1, -1)) >= ?4",
    )?
    .query_map(params![holder, Millis(since), Millis(now), most], |row| {
        row.get(0)
    })?
    .collect()
}

/// How often a holder brought a shard no further.
pub fn failures_of(conn: &Connection, at: &ShardRef, holder: &str) -> Result<u32> {
    conn.prepare_cached(
        "SELECT COUNT(*) FROM leases
         WHERE job_id = ?1 AND shard_index = ?2 AND holder = ?3 AND NOT scoring
           AND state IN ('released', 'lapsed', 'outvoted', 'unpaid')",
    )?
    .query_row(params![at.job_id, at.index, holder], |row| row.get(0))
}

/// Whether the last lease of anybody else who may take shards of this job ended after
/// `since`.
pub fn others_in_guild(
    conn: &Connection,
    job: &Job,
    holder: &str,
    since: DateTime<Utc>,
) -> Result<bool> {
    let last = if job.is_shared() {
        "SELECT expires_at > ?2 FROM leases WHERE holder <> ?1 ORDER BY seq DESC LIMIT 1"
    } else {
        // Peers may have had many leases since.
        "SELECT expires_at > ?2 FROM leases INDEXED BY leases_of_members
         WHERE holder <> ?1 AND worker_key IS NULL ORDER BY seq DESC LIMIT 1"
    };
    let last: Option<bool> = conn
        .prepare_cached(last)?
        .query_row(params![holder, Millis(since)], |row| row.get(0))
        .optional()?;
    Ok(last.unwrap_or(false))
}

/// Whether anybody else had a lease of the job after `since`.
pub fn others_in_job(
    conn: &Connection,
    job_id: &str,
    holder: &str,
    since: DateTime<Utc>,
) -> Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM leases
                        WHERE job_id = ?1 AND holder <> ?2 AND expires_at > ?3)",
    )?
    .query_row(params![job_id, holder, Millis(since)], |row| row.get(0))
}

/// How often workers began a shard of a job and did not finish it.
pub fn times_given_up(conn: &Connection, job_id: &str) -> Result<u32> {
    conn.prepare_cached(
        "SELECT COUNT(*) FROM leases
         WHERE job_id = ?1 AND NOT scoring AND state IN ('released', 'lapsed')",
    )?
    .query_row([job_id], |row| row.get(0))
}

pub fn expired_leases(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<LeaseRow>> {
    conn.prepare_cached("SELECT * FROM leases WHERE state = 'active' AND expires_at <= ?1")?
        .query_map([Millis(now)], LeaseRow::from_row)?
        .collect()
}

/// Undecided results for a shard, in the order they were leased.
pub fn submitted_leases(conn: &Connection, at: &ShardRef) -> Result<Vec<LeaseRow>> {
    conn.prepare_cached(
        "SELECT * FROM leases WHERE job_id = ?1 AND shard_index = ?2 AND state = 'submitted'
         ORDER BY seq",
    )?
    .query_map(params![at.job_id, at.index], LeaseRow::from_row)?
    .collect()
}

/// Whether others still look at a result of this holder.
pub fn awaits_verdict(conn: &Connection, holder: &str) -> Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM leases JOIN shards USING (job_id, shard_index)
                        WHERE holder = ?1 AND state = 'submitted' AND NOT scoring
                          AND phase IN ('audit', 'tie_break'))",
    )?
    .query_row([holder], |row| row.get(0))
}

/// Results and scores of a holder that others contradicted, the latest first. There was no
/// verdict about those that are `unpaid`.
pub fn contradicted_leases(conn: &Connection, holder: &str) -> Result<Vec<LeaseRow>> {
    conn.prepare(
        "SELECT * FROM leases
         WHERE holder = ?1 AND state IN ('outvoted', 'unpaid')
           AND (state = 'outvoted' OR contradicted)
         ORDER BY seq DESC",
    )?
    .query_map([holder], LeaseRow::from_row)?
    .collect()
}

/// How many results of a holder count in each job without an audit. The latest job
/// comes first.
pub fn unaudited_results(conn: &Connection, holder: &str) -> Result<Vec<(String, u32)>> {
    conn.prepare(
        "SELECT job_id, COUNT(*) FROM leases JOIN shards USING (job_id, shard_index)
         WHERE holder = ?1 AND state = 'paid' AND NOT scoring
           AND phase = 'verified' AND NOT audited
         GROUP BY job_id ORDER BY MAX(seq) DESC",
    )?
    .query_map([holder], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

/// Results of a holder that wait for a verdict on an earlier one, in order. Their
/// shards are still in the first phase, and nobody can lease them.
///
/// `next_only` leaves out those that have to wait for another verdict.
pub fn waiting_results(conn: &Connection, holder: &str, next_only: bool) -> Result<Vec<LeaseRow>> {
    conn.prepare_cached(
        "WITH undecided AS (
             SELECT leases.*, phase FROM leases JOIN shards USING (job_id, shard_index)
             WHERE holder = ?1 AND state = 'submitted' AND NOT scoring)
         SELECT * FROM undecided
         WHERE phase = 'primary' AND (NOT ?2 OR handed_in < COALESCE(
             (SELECT MIN(handed_in) FROM undecided WHERE phase <> 'primary'),
             handed_in + 1))
         ORDER BY handed_in",
    )?
    .query_map(params![holder, next_only], LeaseRow::from_row)?
    .collect()
}

/// Undecided results of a holder that nobody else has begun to look at.
pub fn unseen_results(conn: &Connection, holder: &str) -> Result<Vec<LeaseRow>> {
    conn.prepare_cached(
        "SELECT leases.* FROM leases JOIN shards USING (job_id, shard_index)
         WHERE holder = ?1 AND state = 'submitted' AND NOT scoring
           AND phase IN ('primary', 'audit')
           AND NOT EXISTS (
               SELECT 1 FROM leases AS other
               WHERE other.job_id = shards.job_id
                 AND other.shard_index = shards.shard_index
                 AND other.id <> leases.id AND other.state IN ('active', 'submitted'))
         ORDER BY handed_in",
    )?
    .query_map([holder], LeaseRow::from_row)?
    .collect()
}

pub fn set_lease_state(conn: &Connection, id: &str, state: LeaseState) -> Result<()> {
    conn.prepare_cached("UPDATE leases SET state = ?2 WHERE id = ?1")?
        .execute(params![id, state])?;
    Ok(())
}

/// Go on without a score.
pub fn set_aside(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("UPDATE leases SET set_aside = 1 WHERE id = ?1", [id])?;
    Ok(())
}

/// Remember that members did not agree about a text.
pub fn mark_contradicted(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("UPDATE leases SET contradicted = 1 WHERE id = ?1", [id])?;
    Ok(())
}

/// Move the end of a lease, also to an earlier time.
pub fn set_lease_end(conn: &Connection, id: &str, expires_at: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "UPDATE leases SET expires_at = ?2 WHERE id = ?1",
        params![id, Millis(expires_at)],
    )?;
    Ok(())
}

pub fn set_lease_output(conn: &Connection, id: &str, sha256: &str) -> Result<()> {
    set_output(conn, id, Some(sha256))
}

fn set_output(conn: &Connection, id: &str, output: Option<&str>) -> Result<()> {
    let changed = conn
        .prepare_cached("UPDATE leases SET output_sha256 = ?2 WHERE id = ?1")?
        .execute((id, output))?;
    if changed == 0 {
        conn.prepare_cached("UPDATE relays SET output_sha256 = ?2 WHERE lease_id = ?1")?
            .execute((id, output))?;
    }
    Ok(())
}

pub fn knows_output(conn: &Connection, id: &str, digest: &str) -> Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM leases WHERE id = ?1 AND output_sha256 = ?2)
             OR EXISTS (SELECT 1 FROM relays WHERE lease_id = ?1 AND output_sha256 = ?2)",
    )?
    .query_row((id, digest), |row| row.get(0))
}

/// No upload for this lease can still be needed.
pub fn has_ended(conn: &Connection, id: &str) -> Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM leases WHERE id = ?1 AND state <> 'active')
             OR EXISTS (SELECT 1 FROM relays r JOIN borrowed_leases b USING (peer, lease_id)
                        WHERE r.lease_id = ?1 AND b.state <> 'held')",
    )?
    .query_row([id], |row| row.get(0))
}

/// Forget the outputs of up to `most` leases that ended without a receipt.
/// For each unused file, return the last lease and its digest so we can retry a deletion.
pub fn forget_unused_outputs(conn: &Connection, most: u32) -> Result<Vec<(String, String)>> {
    let ended: Vec<(String, String)> = conn
        .prepare_cached(
            "SELECT * FROM (
                SELECT id, output_sha256 FROM leases
                WHERE state IN ('lapsed', 'released') AND NOT scoring AND output_sha256 IS NOT NULL
                ORDER BY seq LIMIT ?1
             )
             UNION ALL
             SELECT lease_id, output_sha256 FROM relays WHERE unused AND output_sha256 IS NOT NULL
             LIMIT ?1",
        )?
        .query_map([most], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_>>()?;
    let mut unused = vec![];
    for (id, output) in ended {
        set_output(conn, &id, None)?;
        let is_used: bool = conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM leases WHERE output_sha256 = ?1)
                 OR EXISTS (SELECT 1 FROM relays WHERE output_sha256 = ?1)",
            )?
            .query_row([&output], |row| row.get(0))?;
        if !is_used {
            unused.push((id, output));
        }
    }
    Ok(unused)
}

pub fn store_receipt(conn: &Connection, id: &str, receipt: &ShardReceipt) -> Result<()> {
    let text = serde_json::to_string(receipt).map_err(corrupt)?;
    conn.execute(
        "UPDATE leases SET state = 'submitted', receipt = ?2,
             handed_in = (SELECT MAX(handed_in) + 1 FROM leases)
         WHERE id = ?1",
        [id, &text],
    )?;
    Ok(())
}

/// What this Guild knows about the texts of a peer.
pub fn peer_record(conn: &Connection, domain: &str) -> Result<PeerRecord> {
    conn.prepare_cached(
        "SELECT COALESCE((SELECT passed_ncu FROM peers WHERE domain = ?1), 0.0),
                (SELECT COUNT(*) FROM peer_cases WHERE domain = ?1)",
    )?
    .query_row([domain], |row| {
        Ok(PeerRecord {
            passed_ncu: row.get(0)?,
            open_cases: row.get(1)?,
        })
    })
}

/// Save a record, except for its cases.
pub fn save_peer_record(conn: &Connection, domain: &str, record: &PeerRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO peers (domain, passed_ncu) VALUES (?1, ?2)
         ON CONFLICT DO UPDATE SET passed_ncu = excluded.passed_ncu",
        params![domain, record.passed_ncu],
    )?;
    Ok(())
}

/// Open a case against a worker of a peer. Returns `false` if there is one.
pub fn open_peer_case(conn: &Connection, worker: &Identity, now: DateTime<Utc>) -> Result<bool> {
    let added = conn.execute(
        "INSERT INTO peer_cases (domain, handle, opened_at) VALUES (?1, ?2, ?3)
         ON CONFLICT DO NOTHING",
        params![worker.guild_domain, worker.handle, Millis(now)],
    )?;
    Ok(added == 1)
}

/// Returns `false` if there is none.
pub fn close_peer_case(conn: &Connection, domain: &str, handle: &str) -> Result<bool> {
    let closed = conn.execute(
        "DELETE FROM peer_cases WHERE domain = ?1 AND handle = ?2",
        [domain, handle],
    )?;
    Ok(closed == 1)
}

pub fn has_peer_case(conn: &Connection, worker: &Identity) -> Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM peer_cases WHERE domain = ?1 AND handle = ?2)",
    )?
    .query_row([&worker.guild_domain, &worker.handle], |row| row.get(0))
}

/// The workers of a peer with an open case, and since when, the latest first.
pub fn peer_cases(conn: &Connection, domain: &str) -> Result<Vec<(String, DateTime<Utc>)>> {
    conn.prepare(
        "SELECT handle, opened_at FROM peer_cases WHERE domain = ?1
         ORDER BY opened_at DESC, handle",
    )?
    .query_map([domain], |row| {
        Ok((row.get("handle")?, time(row, "opened_at")?))
    })?
    .collect()
}

/// Mark what counts without an audit although this worker of a peer wrote it.
pub fn mark_doubtful(conn: &Connection, worker: &Identity) -> Result<()> {
    conn.execute(
        "UPDATE shards SET doubtful = 1
         WHERE phase = 'verified' AND NOT audited AND (job_id, shard_index) IN (
             SELECT job_id, shard_index FROM leases
             WHERE holder = ?1 AND state = 'paid' AND NOT scoring
               AND worker_id = ?2 COLLATE NOCASE)",
        [&worker.guild_domain, &worker.canonical_id()],
    )?;
    Ok(())
}

fn account_at(row: &Row<'_>) -> Result<GuildAccount> {
    Ok(GuildAccount {
        number: row.get::<_, i64>(0)?.cast_unsigned(),
        total_ncu: row.get(1)?,
        digest: row.get(2)?,
    })
}

/// What this Guild owes a peer.
pub fn account(conn: &Connection, peer: &str) -> Result<GuildAccount> {
    let account = conn
        .prepare_cached(
            "SELECT number, total_ncu, digest FROM account_entries
             WHERE peer = ?1 ORDER BY number DESC LIMIT 1",
        )?
        .query_row([peer], account_at)
        .optional()?;
    Ok(account.unwrap_or_default())
}

/// Add the latest entry of an account.
pub fn insert_account_entry(
    conn: &Connection,
    peer: &str,
    account: &GuildAccount,
    entry: &AccountEntry,
) -> Result<()> {
    let json = serde_json::to_string(entry).map_err(corrupt)?;
    conn.execute(
        "INSERT INTO account_entries (peer, number, lease_id, entry, total_ncu, digest)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            peer,
            entry.number.cast_signed(),
            entry.lease_id,
            json,
            account.total_ncu,
            account.digest,
        ],
    )?;
    Ok(())
}

/// The next entries and the account as it stood at the last of them.
pub fn account_page(
    conn: &Connection,
    peer: &str,
    after: u64,
    mut room: usize,
) -> Result<(GuildAccount, Vec<AccountEntry>)> {
    let after = i64::try_from(after).unwrap_or(i64::MAX);
    let mut statement = conn.prepare_cached(
        "SELECT number, total_ncu, digest, entry FROM account_entries
         WHERE peer = ?1 AND number > ?2 ORDER BY number LIMIT 1000",
    )?;
    let mut rows = statement.query(params![peer, after])?;
    let mut entries = Vec::new();
    let mut end = None;
    while let Some(row) = rows.next()? {
        let json: String = row.get(3)?;
        let bytes = json.len() + 1; // Include the comma.
        // Even a long first entry has to get through or the peer would be stuck.
        if bytes > room && !entries.is_empty() {
            break;
        }
        room = room.saturating_sub(bytes);
        entries.push(serde_json::from_str(&json).map_err(corrupt)?);
        end = Some(account_at(row)?);
    }
    // If the peer asks past the end, show where the account actually ends.
    let end = match end {
        Some(end) => end,
        None => account(conn, peer)?,
    };
    Ok((end, entries))
}

/// An escrow together with the publication its requester reported.
#[derive(Debug, Clone)]
pub struct EscrowRow {
    pub escrow: OpennessEscrow,
    pub claim: Option<ClaimRow>,
}

/// A publication that the requester reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimRow {
    pub report: PublicationClaim,
    pub reported_at: DateTime<Utc>,
    /// Why the last check did not confirm the report.
    pub problem: Option<String>,
    /// `None` if only an operator can decide.
    pub next_check_at: Option<DateTime<Utc>>,
}

impl EscrowRow {
    fn from_row(row: &Row<'_>) -> Result<Self> {
        let status: String = row.get("status")?;
        let claimed_at = optional_time(row, "claimed_at")?;
        let claim = match claimed_at {
            None => None,
            Some(reported_at) => Some(ClaimRow {
                report: PublicationClaim {
                    revision: row.get("claim_revision")?,
                    path: row
                        .get::<_, Option<String>>("claim_path")?
                        .unwrap_or_default(),
                    sha256: row.get("claim_sha256")?,
                },
                reported_at,
                problem: row.get("claim_problem")?,
                next_check_at: optional_time(row, "next_check_at")?,
            }),
        };
        Ok(Self {
            escrow: OpennessEscrow {
                job_id: row.get("job_id")?,
                requester_id: row.get("requester_id")?,
                locked_ncu: row.get("locked_ncu")?,
                decaying_ncu: row.get("decaying_ncu")?,
                locked_at: time(row, "locked_at")?,
                publish_target_uri: row.get("publish_target")?,
                license: row.get("license")?,
                publication_window_hours: row.get("window_hours")?,
                deadline: optional_time(row, "deadline")?,
                status: match status.as_str() {
                    "locked" => EscrowStatus::Locked,
                    "settled" => EscrowStatus::Settled,
                    "forfeited" => EscrowStatus::Forfeited,
                    "released" => EscrowStatus::Released,
                    _ => return Err(FromSqlError::InvalidType.into()),
                },
                published_digest: row.get("published_digest")?,
            },
            claim,
        })
    }
}

pub fn save_escrow(conn: &Connection, row: &EscrowRow) -> Result<()> {
    let escrow = &row.escrow;
    let status = match escrow.status {
        EscrowStatus::Locked => "locked",
        EscrowStatus::Settled => "settled",
        EscrowStatus::Forfeited => "forfeited",
        EscrowStatus::Released => "released",
    };
    let claim = row.claim.as_ref();
    conn.execute(
        "INSERT OR REPLACE INTO escrows
            (job_id, requester_id, locked_ncu, decaying_ncu, locked_at, publish_target, license,
             window_hours, deadline, status, published_digest, claim_revision, claim_path,
             claim_sha256, claimed_at, claim_problem, next_check_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            escrow.job_id,
            escrow.requester_id,
            escrow.locked_ncu,
            escrow.decaying_ncu,
            Millis(escrow.locked_at),
            escrow.publish_target_uri,
            escrow.license,
            escrow.publication_window_hours,
            escrow.deadline.map(Millis),
            status,
            escrow.published_digest,
            claim.map(|claim| &claim.report.revision),
            claim.map(|claim| &claim.report.path),
            claim.map(|claim| &claim.report.sha256),
            claim.map(|claim| Millis(claim.reported_at)),
            claim.and_then(|claim| claim.problem.as_ref()),
            claim.and_then(|claim| claim.next_check_at).map(Millis),
        ],
    )?;
    Ok(())
}

pub fn escrow(conn: &Connection, job_id: &str) -> Result<EscrowRow> {
    conn.prepare_cached("SELECT * FROM escrows WHERE job_id = ?1")?
        .query_row([job_id], EscrowRow::from_row)
}

/// Escrows past their deadline with no publication reported in time.
pub fn overdue_escrows(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<EscrowRow>> {
    conn.prepare_cached(
        "SELECT * FROM escrows
         WHERE status = 'locked' AND deadline < ?1 AND claimed_at IS NULL",
    )?
    .query_map([Millis(now)], EscrowRow::from_row)?
    .collect()
}

/// Escrows with a report that has to be looked at now.
pub fn escrows_to_check(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<EscrowRow>> {
    conn.prepare_cached(
        "SELECT * FROM escrows WHERE status = 'locked' AND next_check_at <= ?1
         ORDER BY next_check_at",
    )?
    .query_map([Millis(now)], EscrowRow::from_row)?
    .collect()
}

/// Escrows with a report that is not decided yet.
pub fn claimed_escrows(conn: &Connection) -> Result<Vec<EscrowRow>> {
    conn.prepare(
        "SELECT * FROM escrows WHERE status = 'locked' AND claimed_at IS NOT NULL
         ORDER BY claimed_at",
    )?
    .query_map([], EscrowRow::from_row)?
    .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use hearth_core::Score;

    use super::*;

    /// A database as an earlier version left it.
    pub(crate) fn at_version(version: u32, path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        for migration in &MIGRATIONS[..version as usize] {
            conn.execute_batch(migration).unwrap();
        }
        conn.pragma_update(None, "user_version", version).unwrap();
        conn
    }

    #[test]
    fn upgrading_preserves_the_controller_pin_without_activation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(46, &path);
        old.execute(
            "INSERT OR REPLACE INTO controller_audience(slot,domain,partners)
          VALUES(1,'home.example',X'0102')",
            [],
        )
        .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let query = "SELECT owner_attempt_limit FROM controller_audience
              WHERE slot=1 AND domain='home.example' AND partners=X'0102'";
        let empty: Option<u32> = db.query_row(query, [], |r| r.get(0)).unwrap();
        assert_eq!(empty, None);
        for bad in [0i64, -1, 2_147_483_649] {
            assert!(
                db.execute(
                    "UPDATE controller_audience SET owner_attempt_limit=?1",
                    [bad]
                )
                .is_err()
            );
        }
        db.execute(
            "UPDATE controller_audience SET owner_attempt_limit=2147483648",
            [],
        )
        .unwrap();
        drop(db);
        let db = open(&path).unwrap();
        assert_eq!(
            db.query_row(query, [], |r| r.get::<_, u32>(0)).unwrap(),
            2_147_483_648
        );
    }

    #[test]
    fn upgrading_separates_new_dispatches_from_earlier_private_polls() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(45, &path);
        old.execute_batch("INSERT INTO scoped_clock VALUES(1,7909);
            INSERT INTO members VALUES('m','m','key',1,0,0,0);
            INSERT INTO owner_devices(id,generation,owner,device_key,fingerprint,request_id,proof,registered_s)
                VALUES('d',1,'m','control','fingerprint','r','{}',10);
            INSERT INTO managed_pools VALUES(printf('%064d',0),'host');
            INSERT INTO managed_bindings VALUES('d',1,'m','exec',printf('%064d',0),'i','b','req',1234,X'01');
            INSERT INTO managed_polls VALUES('exec','ordinary','reference',X'010203',X'040506',NULL);
            INSERT INTO trial_admissions(member,member_key,request,version,proposal,order_id,job,digest,submitted,decided_ms,receipt)
                VALUES('m','key',hex(zeroblob(16)),1,hex(zeroblob(16)),hex(zeroblob(16)),hex(zeroblob(16)),hex(zeroblob(32)),X'0708',7000,X'090A');
        ").unwrap();
        assert!(old.prepare("SELECT * FROM trial_polls").is_err());
        drop(old);
        let backup = dir.path().join("pre-dispatch.db");
        std::fs::copy(&path, &backup).unwrap();
        for _ in 0..2 {
            let db = open(&path).unwrap();
            let state:(u32,u32,u32,u32)=db.query_row("SELECT observed_ms,
                (SELECT COUNT(*) FROM managed_polls WHERE execution='exec' AND request='ordinary' AND evidence=X'010203' AND disposition=X'040506' AND lease IS NULL),
                (SELECT COUNT(*) FROM trial_admissions WHERE confirmed_order IS NULL AND receipt=X'090A' AND submitted=X'0708'),
                (SELECT COUNT(*) FROM trial_polls) FROM scoped_clock",[],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
            assert_eq!(state, (7909, 1, 1, 0));
            assert!(
                db.execute_batch(
                    "INSERT INTO trial_polls VALUES('missing',hex(zeroblob(16)),
                hex(zeroblob(32)),hex(zeroblob(16)),hex(zeroblob(32)),x'01',x'02')"
                )
                .is_err()
            );
        }
        let restore = dir.path().join("restored.db");
        std::fs::copy(backup, &restore).unwrap();
        let db = Connection::open(restore).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            45
        );
        assert!(db.prepare("SELECT * FROM trial_polls").is_err());
        let retained: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM managed_polls WHERE disposition=X'040506')
            AND EXISTS(SELECT 1 FROM trial_admissions WHERE receipt=X'090A')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(retained);
    }

    #[test]
    fn upgrading_without_any_trial_admission_preserves_the_queue_and_device_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(44, &path);
        old.execute_batch(
            "INSERT INTO scoped_clock VALUES(1,7392);
            INSERT INTO members VALUES('m','m','key',1,0,0,0);
            INSERT INTO managed_jobs(job,owner,manifest,signature,salt,registered_ms)
                VALUES('j','m','doc','sig','salt',1);
            INSERT INTO managed_slots(slot,job,shard,attempt,state) VALUES('s','j',0,1,'held');",
        )
        .unwrap();
        drop(old);
        let backup = dir.path().join("pre-upgrade.db");
        std::fs::copy(&path, &backup).unwrap();
        for _ in 0..2 {
            let db = open(&path).unwrap();
            assert_eq!(
                db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                    .unwrap(),
                GUILD_SCHEMA_VERSION
            );
            let snapshot: (i64, u32, u32, u32) = db
                .query_row(
                    "SELECT observed_ms,
                (SELECT COUNT(*) FROM trial_admissions),(SELECT COUNT(*) FROM managed_jobs),
                (SELECT COUNT(*) FROM managed_bindings) FROM scoped_clock",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
            assert_eq!(snapshot, (7392, 0, 1, 0));
            assert!(held(&db));
            let rejected=db.execute("INSERT INTO trial_admissions VALUES(
                'missing','key',hex(zeroblob(16)),1,hex(zeroblob(16)),hex(zeroblob(16)),hex(zeroblob(16)),hex(zeroblob(32)),
                x'01','absent',123,x'02')",[]).unwrap_err();
            assert_eq!(
                rejected.sqlite_error_code(),
                Some(rusqlite::ErrorCode::ConstraintViolation)
            );
        }
        let restored = dir.path().join("restored.db");
        std::fs::copy(backup, &restored).unwrap();
        let db = Connection::open(restored).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            44
        );
        assert_eq!(
            db.query_row("SELECT observed_ms FROM scoped_clock", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            7392
        );
        assert!(db.prepare("SELECT * FROM trial_admissions").is_err());
        assert!(held(&db));

        fn held(db: &Connection) -> bool {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM managed_slots s JOIN managed_jobs j ON j.job=s.job
                 WHERE s.slot='s' AND s.attempt=1 AND s.state='held' AND j.manifest='doc' AND j.signature='sig')",
                [], |r|r.get(0)
            ).unwrap()
        }
    }

    #[test]
    fn upgrading_opens_an_empty_wait_history_without_adjusting_the_clock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(43, &path);
        old.execute_batch("INSERT INTO scoped_clock VALUES(1,5000)")
            .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let snapshot: (i64, u32) = db
            .query_row(
                "SELECT observed_ms,(SELECT COUNT(*) FROM scoped_waits) FROM scoped_clock",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(snapshot, (5000, 0));
        assert!(db.execute("INSERT INTO scoped_waits
          VALUES('absent',hex(zeroblob(16)),hex(zeroblob(32)),hex(zeroblob(32)),'absent',5001,x'01',x'01')",[]).is_err());
    }

    #[test]
    fn upgrading_preserves_intake_without_inventing_any_execution_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(42, &path);
        old.execute_batch("INSERT INTO scoped_clock VALUES(1,4000)")
            .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let counts: (u32, u32, i64) = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM managed_stop_sets),
                (SELECT COUNT(*) FROM managed_stop_proofs),observed_ms FROM scoped_clock",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 0, 4000));
        assert!(
            db.execute(
                "INSERT INTO managed_stop_sets VALUES('owner','absent',x'01',x'02')",
                []
            )
            .is_err()
        );
        assert!(
            db.execute(
                "INSERT INTO managed_stop_proofs VALUES('owner','absent','device',1,1,
            lower(hex(randomblob(32))),x'01',4001)",
                []
            )
            .is_err()
        );
    }

    #[test]
    fn upgrading_never_confirms_a_trial_publication() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(41, &path);
        old.execute_batch("INSERT INTO scoped_clock VALUES(1,4000)")
            .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let counts:(u32,u32,u32,i64)=db.query_row(
            "SELECT (SELECT COUNT(*) FROM scoped_escrows),(SELECT COUNT(*) FROM scoped_reports),
                    (SELECT COUNT(*) FROM scoped_observations),observed_ms FROM scoped_clock",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        assert_eq!(counts, (0, 0, 0, 4000));
        assert!(
            db.execute(
                "INSERT INTO scoped_reports VALUES('missing',x'01',5000)",
                []
            )
            .is_err()
        );
    }

    #[test]
    fn upgrading_records_no_download_without_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(40, &path);
        old.execute_batch("INSERT INTO scoped_clock VALUES(1,4000)")
            .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let counts: (u32, i64) = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM scoped_downloads),observed_ms FROM scoped_clock",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 4000));
        assert!(
            db.execute(
                "INSERT INTO scoped_downloads VALUES(
            'missing',lower(hex(randomblob(16))),x'01',lower(hex(randomblob(32))),x'02',5000)",
                []
            )
            .is_err()
        );
    }

    #[test]
    fn upgrading_does_not_treat_a_rehearsal_as_a_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(39, &path);
        old.execute_batch("INSERT INTO scoped_clock VALUES(1,4000)")
            .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let counts: (u32, i64) = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM scoped_journal),observed_ms FROM scoped_clock",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 4000));
        let insert="INSERT INTO scoped_journal
            VALUES(?1,'a',?2,1,lower(hex(randomblob(32))),lower(hex(zeroblob(32))),lower(hex(randomblob(32))),
                lower(hex(zeroblob(16))),0,?3,x'01',NULL)";
        assert!(db.execute(insert, params!["provider", "b", true]).is_err());
        db.execute(insert, params!["home", "b", true]).unwrap();
        assert!(db.execute(insert, params!["home", "c", true]).is_err());
        db.execute(insert, params!["home", "c", false]).unwrap();
    }

    #[test]
    fn upgrading_never_synthesizes_an_answer_or_an_audit_from_a_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(38, &path);
        old.execute_batch("INSERT INTO scoped_clock VALUES(1,4000)")
            .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let counts:(u32,u32,u32,u32,i64)=db.query_row(
            "SELECT (SELECT COUNT(*) FROM scoped_witnesses),(SELECT COUNT(*) FROM scoped_samples),
                    (SELECT COUNT(*) FROM scoped_questions),(SELECT COUNT(*) FROM scoped_opinions),observed_ms FROM scoped_clock",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
        assert_eq!(counts, (0, 0, 0, 0, 4000));
        assert!(
            db.execute(
                "INSERT INTO scoped_witnesses VALUES(lower(hex(randomblob(32))),
            'missing',x'01',x'02',x'03',x'04',5000)",
                []
            )
            .is_err()
        );
    }

    #[test]
    fn upgrading_does_not_extend_credit_or_convert_a_dry_choice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(37, &path);
        old.execute_batch("INSERT INTO members VALUES('m','m','key',1,0,0,0);
            INSERT INTO scoped_jobs VALUES('00000000000000000000000000000001','m','key','pin','doc',
              x'01',x'02',lower(hex(randomblob(16))),1,NULL,NULL);
            INSERT INTO scoped_writers SELECT job,'other','peer','writer','key' FROM scoped_jobs;
            INSERT INTO scoped_choices SELECT lower(hex(randomblob(32))),job,0,1,lower(hex(randomblob(16))),
              member,x'01',lower(hex(randomblob(32))),x'02',x'03',1,NULL,NULL FROM scoped_writers;").unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let counts: (u32, u32, u32) = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM scoped_choices),
            (SELECT COUNT(*) FROM scoped_preparations),(SELECT COUNT(*) FROM scoped_commitments)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 0, 0));
        assert_eq!(reserved_ncu(&db, "m").unwrap(), 0.0);
        assert!(
            db.execute("INSERT INTO scoped_commitments VALUES('unknown',x'00')", [])
                .is_err()
        );
    }

    #[test]
    fn upgrading_keeps_staged_jobs_and_creates_no_bids_or_active_leases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(36, &path);
        old.execute_batch("INSERT INTO members VALUES('m','m','key',1,0,0,0);
            INSERT INTO scoped_jobs(job,owner,member_key,broker_key,manifest,approval,stage,request,recorded_ms)
            VALUES(lower(hex(randomblob(16))),'m','key','pin','doc',x'01',x'02',lower(hex(randomblob(16))),1);").unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let counts: (u32, u32, u32) = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM scoped_jobs),
                    (SELECT COUNT(*) FROM scoped_bids),(SELECT COUNT(*) FROM scoped_choices)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 0, 0));
        assert_eq!(active_leases_of(&db, "m").unwrap(), 0);
    }

    #[test]
    fn upgrading_never_invents_a_scoped_job_or_a_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(35, &path);
        old.execute_batch(
            "INSERT INTO members VALUES('m','m','key',1,0,0,0);
            INSERT INTO managed_jobs(job,owner,manifest,signature,salt,registered_ms)
            VALUES('j','m','doc','sig','salt',1);",
        )
        .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        let counts: (u32, u32, u32) = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM managed_jobs),
                     (SELECT COUNT(*) FROM scoped_jobs),(SELECT COUNT(*) FROM scoped_writers)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 0, 0));
    }

    #[test]
    fn upgrading_does_not_advertise_enrollments_or_drop_work() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let db = at_version(34, &path);
        db.execute_batch(
            "INSERT INTO members VALUES('m','m','key',1,0,0,0);
            INSERT INTO owner_devices(id,generation,owner,device_key,fingerprint,request_id,proof,registered_s)
                VALUES('d',1,'m','control','fingerprint','r','{}',10);
            INSERT INTO managed_pools VALUES(printf('%064d',0),'host');
            INSERT INTO managed_bindings VALUES('d',1,'m','exec',printf('%064d',0),'i','b','req',1234,X'01');
            INSERT INTO managed_jobs(job,owner,manifest,signature,salt,registered_ms)
                VALUES('j','m','doc','sig','salt',1);
            INSERT INTO managed_slots(slot,job,shard,attempt,state) VALUES('s','j',0,1,'held');",
        ).unwrap();
        drop(db);
        let db = open(&path).unwrap();
        let row:(u32,u32,u32,u32)=db.query_row(
            "SELECT (SELECT count(*) FROM capacity_heads),(SELECT count(*) FROM capacity_challenges),
             (SELECT count(*) FROM capacity_polls),(SELECT count(*) FROM managed_slots WHERE state='held')",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        assert_eq!(row, (0, 0, 0, 1));
        assert!(devices::control_key(&db, "exec").unwrap());
    }

    #[test]
    fn a_new_observation_table_cannot_infer_a_start_from_a_held_slot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let db = at_version(33, &path);
        db.execute_batch(
            "INSERT INTO members VALUES('m','m','key',1,0,0,0);
            INSERT INTO managed_jobs(job,owner,manifest,signature,salt,registered_ms)
                VALUES('j','m','doc','sig','salt',1);
            INSERT INTO managed_slots(slot,job,shard,attempt,state) VALUES('s','j',0,1,'held');",
        )
        .unwrap();
        drop(db);
        let db = open(&path).unwrap();
        let row:(u32,u32)=db.query_row(
            "SELECT (SELECT COUNT(*) FROM managed_starts), (SELECT COUNT(*) FROM managed_slots WHERE state='held')",
            [],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(row, (0, 1));
    }

    #[test]
    fn the_managed_archive_does_not_promote_prior_slots_to_paid_results() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let db = at_version(32, &path);
        db.execute_batch(
            "INSERT INTO members VALUES('m','m','key',1,0,0,0);
            INSERT INTO managed_jobs(job,owner,manifest,signature,salt,registered_ms)
                VALUES('j','m','doc','sig','salt',1);
            INSERT INTO managed_slots(slot,job,shard) VALUES('s','j',0);",
        )
        .unwrap();
        drop(db);
        let db = open(&path).unwrap();
        let row: (u32, u32, f64) = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM managed_receipts),
             (SELECT COUNT(*) FROM managed_slots WHERE state='open'),ncu FROM members WHERE id='m'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, (0, 1, 1.0));
    }

    #[test]
    fn an_upgraded_guild_has_no_implicit_managed_capacity_or_work() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let db = at_version(31, &path);
        db.execute_batch("INSERT INTO members VALUES('m','m','key',0,0,0,0);")
            .unwrap();
        db.execute(
            "INSERT INTO managed_pools VALUES(?1,'host')",
            ["a".repeat(64)],
        )
        .unwrap();
        drop(db);
        let db = open(&path).unwrap();
        assert_eq!(active_leases_of(&db, "m").unwrap(), 0);
        assert!(devices::reserved(&db, "host").unwrap());
        for table in [
            "managed_slots",
            "managed_attempts",
            "managed_jobs",
            "managed_polls",
        ] {
            let size: u32 = db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(size, 0);
        }
    }

    #[test]
    fn existing_control_devices_gain_no_rights_on_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(30, &path);
        old.execute_batch("INSERT INTO members VALUES ('m','m','key',0,0,0,0);
            INSERT INTO owner_devices(id,generation,owner,device_key,fingerprint,request_id,proof,registered_s)
            VALUES('d',1,'m','control','fingerprint','r','{}',10);").unwrap();
        assert!(devices::control_key(&old, "control").unwrap());
        assert!(!devices::control_key(&old, "unknown").unwrap());
        drop(old);
        let db = open(&path).unwrap();
        assert!(devices::control_key(&db, "control").unwrap());
        for table in ["managed_bindings", "managed_permissions", "managed_pools"] {
            let size: u32 = db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(size, 0);
        }
        let pool = "a".repeat(64);
        db.execute("INSERT INTO managed_pools VALUES(?1,'host')", [&pool])
            .unwrap();
        db.execute(
            "INSERT INTO managed_bindings VALUES('d',1,'m','exec',?1,'i','b','req',1234,X'01')",
            [&pool],
        )
        .unwrap();
        devices::revoke(
            &db,
            "m",
            &hearth_client::device::Target {
                id: "d".into(),
                generation: 1,
            },
            15,
        )
        .unwrap();
        for key in ["exec", "host"] {
            assert!(devices::reserved(&db, key).unwrap());
            assert!(devices::taken(&db, key).unwrap());
            assert!(devices::control_key(&db, key).unwrap());
            assert!(devices::controller_taken(&db, key).unwrap());
            assert!(introductions::other_role(&db, key).unwrap());
        }
        assert!(!devices::taken(&db, "unused").unwrap());
    }

    #[test]
    fn an_upgrade_keeps_the_first_delivery_and_checks_later_payments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(21, &path);
        old.execute_batch(
            r#"INSERT INTO members VALUES ('m', 'm', 'k', 0, 0, 0, 0);
               INSERT INTO relay_jobs VALUES ('j', '{}');
               INSERT INTO borrowed_leases VALUES
                 ('p', 'a', 'm', 'j', 1, 'r', 1, 50, 'delivered', '{}', 20),
                 ('p', 'b', 'm', 'j', 2, 'r', 1, 50, 'delivered', '{}', 10),
                 ('p', 'c', 'm', 'j', 3, 'r', 1, 50, 'held', NULL, NULL),
                 ('p', 'd', 'm', 'other', 1, 'r', 1, 50, 'delivered', '{}', 5);
               INSERT INTO relays VALUES
                 ('a', 'p', '{}', '[]', 50, 100, 'one', 0),
                 ('b', 'p', '{"output_to_score":"two"}', '[]', 50, 100, 'two', 0),
                 ('c', 'p', '{}', '[]', 50, 100, 'three', 0);"#,
        )
        .unwrap();
        drop(old);
        let db = open(&path).unwrap();
        db.execute_batch(
            "UPDATE borrowed_leases SET state = 'delivered', receipt = '{}', delivered_at = 40
             WHERE lease_id = 'c';
             UPDATE peer_publications SET state = 'confirmed', deadline = 100;
             INSERT INTO peer_parts VALUES ('p', 'j', 1, 'one', 6), ('p', 'j', 4, 'three', 7);",
        )
        .unwrap();
        let (count, first): (u32, i64) = db
            .query_row(
                "SELECT COUNT(*), MIN(first_at) FROM peer_publications",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((count, first), (1, 10));
        let pay = |lease: &str| {
            db.execute(
                "UPDATE borrowed_leases SET state = 'paid' WHERE lease_id = ?1",
                [lease],
            )
            .unwrap();
            db.query_row("SELECT state FROM peer_publications", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        assert_eq!(pay("a"), "confirmed");
        assert_eq!(pay("b"), "confirmed");
        let dismiss = || {
            db.execute("UPDATE peer_publications SET state = 'dismissed'", [])
                .unwrap();
        };
        dismiss();
        // The right digest at the wrong position cannot cover this payment.
        assert_eq!(pay("c"), "case");
        dismiss();
        assert_eq!(pay("c"), "dismissed");
    }

    #[test]
    fn an_older_database_is_brought_up_to_date() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(1, &path);
        old.execute_batch(
            "INSERT INTO members VALUES ('m', 'm', 'k', 1.5, 0, 0, 1.0);
             INSERT INTO members VALUES ('lost-one', 'a', 'a', 0, 0, 0, 0.78);
             INSERT INTO members VALUES ('lost-two', 'b', 'b', 0, 0, 0, 0.5);
             INSERT INTO members VALUES ('stopped', 'c', 'c', 0, 0, 0, 0.27);
             INSERT INTO jobs VALUES ('j', 'm', '', '', 0, 0, NULL, NULL);
             INSERT INTO escrows VALUES ('j', 'm', 1, 0, 0, 'hf://a/b', 'MIT', 1, 0, 'locked',
                 NULL, 'commit', 'digest', 0);
             INSERT INTO shards (job_id, shard_index, phase) VALUES ('j', 0, 'audit');
             INSERT INTO leases VALUES (1, 'l', 'j', 0, 'm', 'r', 1, 0, 0, 'submitted',
                 'digest', NULL);",
        )
        .unwrap();
        let tolerant = include_str!("../../../examples/gsm-hard-rlvr.hearth.toml").replace(
            "audit = \"likelihood\"",
            "tolerance = { metric = \"pass_rate\", epsilon = 0.1 }",
        );
        assert!(tolerant.contains("tolerance"));
        old.execute(
            "INSERT INTO jobs VALUES ('tolerant', 'm', ?1, '', 0, 0, NULL, NULL)",
            [tolerant],
        )
        .unwrap();
        let receipt = r#"{"lease_id":"s","job_id":"j","shard_index":0,"runtime":"r",
            "worker":{"handle":"m","guild_domain":"g","public_key":"k"},
            "output_sha256":"digest","scores":[-4.0,1.5e-3,12]}"#;
        old.execute(
            "INSERT INTO leases VALUES (2, 's', 'j', 0, 'm', 'r', 2, 0, 0, 'submitted',
                 'digest', ?1)",
            [receipt],
        )
        .unwrap();
        drop(old);

        for _ in 0..2 {
            let conn = open(&path).unwrap();
            let ncu: f64 = conn
                .query_row("SELECT ncu FROM members WHERE id = 'm'", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(ncu, 1.5);
        }
        let conn = open(&path).unwrap();
        // Whoever got no leases does not get any now.
        let cases: Vec<(String, u32)> = conn
            .prepare("SELECT id, open_cases FROM members ORDER BY open_cases")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        let expected = [("m", 0), ("lost-one", 1), ("lost-two", 2), ("stopped", 3)];
        assert_eq!(cases, expected.map(|(id, open)| (id.to_string(), open)));

        // Their requester could pay for them, so nothing more is reserved.
        assert_eq!(reserved_ncu(&conn, "m").unwrap(), 3.0);

        // Nobody knows which file an older report means, so nothing checks it.
        let claim = escrow(&conn, "j").unwrap().claim.unwrap();
        assert_eq!(
            (claim.report.path.as_str(), claim.next_check_at),
            ("", None)
        );
        assert!(escrows_to_check(&conn, Utc::now()).unwrap().is_empty());
        assert_eq!(claimed_escrows(&conn).unwrap().len(), 1);

        // What has no meaning any more must not make the database unreadable.
        let job = job(&conn, "tolerant").unwrap().unwrap();
        assert_eq!(job.manifest.scheduling.audit, AuditMethod::Rerun);
        let lease = lease(&conn, "l").unwrap().unwrap();
        assert!(!lease.scoring);
        assert_eq!(lease.output_sha256.as_deref(), Some("digest"));
        assert_eq!(lease.receipt, None);
        let scored = super::lease(&conn, "s").unwrap().unwrap().receipt.unwrap();
        let expected = [[-4.0, 0.0], [1.5e-3, 0.0], [12.0, 0.0]].map(Score::from);
        assert_eq!(scored.scores, expected);

        let expected = [0.1 + 0.2, -9_867_630.0, 3.0];
        insert_answers(&conn, "j", &expected).unwrap();
        assert_eq!(answers(&conn, "j", &(0..3)).unwrap(), expected);
        assert_eq!(answers(&conn, "j", &(1..2)).unwrap(), expected[1..2]);

        // Leases still belong to their workers, and a shard has no more than one.
        assert_eq!((lease.holder.as_str(), lease.worker_key), ("m", None));
        assert_eq!(lease.max_output_bytes, None);
        let mut next = LeaseRow {
            id: "next".to_string(),
            state: LeaseState::Active,
            ..super::lease(&conn, "l").unwrap().unwrap()
        };
        insert_lease(&conn, &next).unwrap();
        let seq: u32 = conn
            .query_row("SELECT seq FROM leases WHERE id = 'next'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(seq, 3);
        next.id = "second".to_string();
        assert!(insert_lease(&conn, &next).is_err());
        next.state = LeaseState::Lapsed;
        insert_lease(&conn, &next).unwrap();
        next.at.index = 1;
        next.id = "elsewhere".to_string();
        assert!(insert_lease(&conn, &next).is_err());

        // An audit that is under way goes on to score all completions.
        let at = ShardRef {
            job_id: "j".to_string(),
            index: 0,
        };
        assert_eq!(shard(&conn, &at).unwrap().to_score, None);
        set_completions_to_score(&conn, &at, &[2, 5]).unwrap();
        assert_eq!(shard(&conn, &at).unwrap().to_score, Some(vec![2, 5]));

        conn.pragma_update(None, "user_version", MIGRATIONS.len() as u32 + 1)
            .unwrap();
        drop(conn);
        assert!(open(&path).unwrap_err().to_string().contains("newer"));
    }

    #[test]
    fn an_audit_goes_on_with_the_same_scorers_after_an_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guild.db");
        let old = at_version(9, &path);
        old.execute_batch(
            "INSERT INTO members VALUES ('m', 'm', 'k', 0, 0, 0, 0);
             INSERT INTO jobs VALUES ('j', 'm', '', '', 0, 0, NULL, NULL);",
        )
        .unwrap();
        // The phase of each shard, its scores so far, and if its writer comes next.
        let shards: [(&str, &[&str], bool); 5] = [
            ("audit", &[], false),
            ("audit", &["submitted"], true),
            ("audit", &["lapsed"], false),
            ("audit", &["released", "submitted"], true),
            ("tie_break", &["submitted", "submitted"], false),
        ];
        for (index, (phase, scores, _)) in (0_u32..).zip(&shards) {
            let shard = "INSERT INTO shards (job_id, shard_index, phase) VALUES ('j', ?1, ?2)";
            old.execute(shard, params![index, phase]).unwrap();
            let text = [(&"submitted", false)];
            for (state, scoring) in text.into_iter().chain(scores.iter().map(|s| (s, true))) {
                old.execute(
                    "INSERT INTO leases (id, job_id, shard_index, worker_id, holder, runtime,
                         quoted_ncu, reserved_ncu, granted_at, expires_at, state, scoring)
                     VALUES (hex(randomblob(8)), 'j', ?1, 'm', 'm', 'r', 1, 0, 0, 0, ?2, ?3)",
                    params![index, state, scoring],
                )
                .unwrap();
            }
        }
        drop(old);

        let next: Vec<(bool, bool)> = open(&path)
            .unwrap()
            .prepare("SELECT writer_may_score, peers_may_score FROM shards")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(next, shards.map(|(_, _, writer)| (writer, false)));
    }
}
