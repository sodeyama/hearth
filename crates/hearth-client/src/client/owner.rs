use hearth_core::names::is_lower_hex;
use serde::de::DeserializeOwned;

use crate::api::{JobStatus, MemberStatus};
use crate::connection::{Result, read};
use crate::{Client, ClientError, StatusCode};

fn unavailable() -> ClientError {
    ClientError::Refused {
        status: StatusCode::NOT_FOUND,
        message: "job unavailable".into(),
    }
}

impl Client {
    async fn bounded<T: DeserializeOwned>(&self, path: &str, limit: usize) -> Result<T> {
        let response = self.connection.get(path).await?;
        if response.status() != StatusCode::OK {
            return Err(ClientError::InvalidAnswer("expected HTTP 200".into()));
        }
        Ok(serde_json::from_slice(&read(response, limit).await?)?)
    }

    pub async fn own_jobs(&self) -> Result<Vec<JobStatus>> {
        let mut jobs: Vec<JobStatus> = self.bounded("/v1/jobs", 8 * 1024 * 1024).await?;
        let owner = self.credentials().identity.canonical_id();
        jobs.retain(|job| job.requester_id == owner);
        for job in &jobs {
            check(job)?;
        }
        jobs.sort_unstable_by(|a, b| a.job_id.cmp(&b.job_id));
        if jobs.windows(2).any(|pair| pair[0].job_id == pair[1].job_id) {
            return Err(ClientError::InvalidAnswer("duplicate job".into()));
        }
        Ok(jobs)
    }

    pub async fn own_job(&self, id: &str) -> Result<JobStatus> {
        if !is_lower_hex(id, 32) {
            return Err(unavailable());
        }
        let job: JobStatus = self.bounded(&format!("/v1/jobs/{id}"), 64 * 1024).await?;
        if job.job_id != id || job.requester_id != self.credentials().identity.canonical_id() {
            return Err(unavailable());
        }
        check(&job)?;
        Ok(job)
    }

    pub async fn submit_owned(&self, manifest: String) -> Result<JobStatus> {
        let who = &self.credentials().identity;
        let requester = who.canonical_id();
        let expected = crate::auth::job_id(&who.guild_domain, &requester, &manifest);
        let response = self
            .post_json("/v1/jobs", &self.signed_manifest(manifest))
            .await?;
        let job: JobStatus = serde_json::from_slice(&read(response, 64 * 1024).await?)?;
        if job.requester_id != requester || job.job_id != expected {
            return Err(unavailable());
        }
        check(&job)?;
        Ok(job)
    }

    pub async fn own_balance(&self) -> Result<MemberStatus> {
        let m: MemberStatus = self.bounded("/v1/members/me", 64 * 1024).await?;
        if m.member_id != self.credentials().identity.canonical_id() {
            return Err(unavailable());
        }
        Ok(m)
    }
}

fn check(job: &JobStatus) -> Result<()> {
    let c = &job.shards;
    if !is_lower_hex(&job.job_id, 32)
        || c.total == 0
        || c.open
            .checked_add(c.verified)
            .and_then(|n| n.checked_add(c.failed))
            != Some(c.total)
        || c.audited > c.verified
        || c.doubtful > c.verified
        || job
            .artifact_sha256
            .as_ref()
            .is_some_and(|id| !is_lower_hex(id, 64) || job.closed_at.is_none() || c.verified == 0)
    {
        return Err(ClientError::InvalidAnswer("invalid job status".into()));
    }
    Ok(())
}
