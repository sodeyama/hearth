use super::*;
use hearth_core::{MEMBERS_PER_AUDIT, names::is_lower_hex};
use rusqlite::OpenFlags;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditPool {
    pub observed_ms: i64,
    pub shard: u32,
    pub eligible: usize,
}

impl AuditPool {
    pub fn shortfall(&self) -> usize {
        MEMBERS_PER_AUDIT.saturating_sub(self.eligible)
    }

    pub fn report(&self) -> serde_json::Value {
        serde_json::json!({
            "version":1,"ok":true,"observed_ms":self.observed_ms,"shard":self.shard,
            "required":MEMBERS_PER_AUDIT,"eligible":self.eligible,
            "shortfall":self.shortfall(),"authorized":false
        })
    }
}

impl Broker {
    pub fn audit_pool(
        config: &GuildConfig,
        id: &str,
        shard: u32,
        now: DateTime<Utc>,
    ) -> Result<AuditPool> {
        Self::audit_pool_with_clock(config, id, shard, || now)
    }

    pub fn audit_pool_with_clock(
        config: &GuildConfig,
        id: &str,
        shard: u32,
        clock: impl FnOnce() -> DateTime<Utc>,
    ) -> Result<AuditPool> {
        if !is_lower_hex(id, 32) || config.validate().is_err() {
            return Err(invalid(
                "expected a valid Guild configuration and full job ID",
            ));
        }
        let mut conn = Connection::open_with_flags(
            config.data_dir.join("guild.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let db = conn.transaction()?;
        let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != store::GUILD_SCHEMA_VERSION {
            return Err(conflict("use a broker with the current database schema"));
        }

        let now = clock();
        let job = require_job(&db, id)?;
        let requester = require_member(&db, &job.requester_id)?.identity;
        check_identity(&config.domain, &requester)?;
        let (text, signature) = store::signed_manifest(&db, id)?;
        let manifest = read_manifest(&config.domain, &requester, &text, &signature)?;
        if job_id(&config.domain, &job.requester_id, &text) != id
            || requester.canonical_id() != job.requester_id
            || job.submitted_at > now
            || !job.is_shared()
            || job.closed_at.is_some()
            || manifest.scheduling.audit != AuditMethod::Likelihood
            || shard >= manifest.shard_count()
        {
            return Err(conflict(
                "expected an open shared job and one of its shards",
            ));
        }
        let at = ShardRef {
            job_id: id.into(),
            index: shard,
        };
        if store::shard(&db, &at)?.phase != Phase::Primary {
            return Err(conflict("inspect a shard in the primary phase"));
        }
        let since = now
            .checked_sub_signed(AWAKE_FOR)
            .ok_or_else(|| invalid("clock out of range"))?;
        let offers = store::offers(&db, since, now)?;
        let judges = Self::judges_of(config, &job, &offers);
        let excluded = store::excluded_for_shard(&db, &at, &judges)?;
        let eligible = judges
            .len()
            .checked_sub(excluded)
            .ok_or_else(|| conflict("inconsistent audit count"))?;
        db.commit()?;
        Ok(AuditPool {
            observed_ms: now.timestamp_millis(),
            shard,
            eligible,
        })
    }
}
