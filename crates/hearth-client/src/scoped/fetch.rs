use super::*;
use crate::{api::MAX_OUTPUT_BYTES, auth::sha256_hex};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fetch {
    pub requester: Account,
    pub review: String,
    pub request: String,
    pub issued: i64,
}

impl Record for Fetch {
    fn payload(&self) -> SigningPayload {
        self.requester
            .fields(SigningPayload::new("hearth/scoped/journal/fetch/v1"))
            .field(&self.review)
            .field(&self.request)
            .field(self.issued.to_be_bytes())
    }
}

impl Signed<Fetch> {
    pub fn requested(&self, who: &Account, job: &ScopedJob, now: i64) -> bool {
        let f = &self.body;
        let review = &job.draft().review;
        &review.requester == who
            && &f.requester == who
            && who.valid()
            && f.review == review.reference()
            && id(&f.request)
            && recent(f.issued, now)
            && self.authentic(&who.key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub review: String,
    pub digest: String,
    pub bytes: u64,
    pub shards: u32,
    pub completed: i64,
    pub deadline: i64,
    pub target: String,
    pub license: String,
    pub retrieved: i64,
}

impl Record for Artifact {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/journal/artifact/v1")
            .field(&self.review)
            .field(&self.digest)
            .field(self.bytes.to_be_bytes())
            .field(self.shards.to_be_bytes())
            .field(self.completed.to_be_bytes())
            .field(self.deadline.to_be_bytes())
            .field(&self.target)
            .field(&self.license)
            .field(self.retrieved.to_be_bytes())
    }
}

impl Artifact {
    pub fn describe(job: &ScopedJob, bytes: &[u8], completed: i64, retrieved: i64) -> Option<Self> {
        let d = job.draft();
        if bytes.is_empty()
            || bytes.len() > MAX_OUTPUT_BYTES
            || !bytes.ends_with(b"\n")
            || completed <= 0
            || retrieved < completed
        {
            return None;
        }
        let rows = u64::from(d.workload.dataset_items) * u64::from(d.rollouts_per_prompt);
        if bytes.iter().filter(|&&b| b == b'\n').count() as u64 != rows {
            return None;
        }
        let window = i64::from(d.artifact.publication_deadline_hours) * 3_600_000;
        Some(Self {
            review: d.review.reference(),
            digest: sha256_hex(bytes),
            bytes: bytes.len() as u64,
            shards: d.quote.shards,
            completed,
            deadline: completed.checked_add(window)?,
            target: d.artifact.publish_target.clone(),
            license: d.metadata.license.clone(),
            retrieved,
        })
    }
}

impl Signed<Artifact> {
    pub fn confirms_download(&self, job: &ScopedJob, bytes: &[u8], now: i64) -> bool {
        let d = &self.body;
        d.retrieved <= now
            && self.authentic(&job.draft().review.requester.guild.key)
            && Artifact::describe(job, bytes, d.completed, d.retrieved).as_ref() == Some(d)
    }
}
