use super::*;
use crate::{api::MAX_OUTPUT_BYTES, auth::sha256_hex};
use hearth_core::{Finding as PublicFinding, PublishTarget, names::is_file_path};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub artifact: String,
    pub path: String,
    pub revision: String,
    pub issued: i64,
}

impl Record for Report {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/journal/report/v1")
            .field(&self.artifact)
            .field(&self.path)
            .field(&self.revision)
            .field(self.issued.to_be_bytes())
    }
}

impl Signed<Report> {
    pub fn reported(&self, artifact: &Signed<Artifact>, job: &ScopedJob, at: i64) -> bool {
        let f = &artifact.body;
        let m = &self.body;
        let d = job.draft();
        let who = &d.review.requester;
        m.artifact == f.reference()
            && f.review == d.review.reference()
            && f.target == d.artifact.publish_target
            && f.license == d.metadata.license
            && artifact.authentic(&who.guild.key)
            && self.authentic(&who.key)
            && f.retrieved <= m.issued
            && recent(m.issued, at)
            && at <= f.deadline
            && m.path.len() <= 1024
            && is_file_path(&m.path)
            && m.revision.len() <= 128
            && m.revision.bytes().all(|b| b.is_ascii_graphic())
            && PublishTarget::parse(&f.target).is_some_and(|t| t.accepts_revision(&m.revision))
    }
}

#[derive(Clone, Copy)]
pub struct PublicFile<'a> {
    pub target: &'a str,
    pub path: &'a str,
    pub revision: &'a str,
    pub license: &'a str,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Public,
    Contradicted,
    Unavailable,
}

impl Visibility {
    fn code(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Contradicted => "contradicted",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub report: String,
    pub finding: Visibility,
    pub target: String,
    pub path: String,
    pub revision: String,
    pub license: String,
    pub digest: String,
    pub observed: i64,
}

impl Record for Observation {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/journal/observation/v1")
            .field(&self.report)
            .field(self.finding.code())
            .field(&self.target)
            .field(&self.path)
            .field(&self.revision)
            .field(&self.license)
            .field(&self.digest)
            .field(self.observed.to_be_bytes())
    }
}

impl Observation {
    pub fn simulate(
        artifact: &Artifact,
        claim: &Report,
        file: Option<PublicFile<'_>>,
        at: i64,
    ) -> Option<Self> {
        if claim.artifact != artifact.reference() || at < claim.issued {
            return None;
        }
        let (finding, license, digest) = match file {
            None => (Visibility::Unavailable, String::new(), String::new()),
            Some(f) => {
                if f.target != artifact.target
                    || f.revision != claim.revision
                    || f.path != claim.path
                    || f.license.trim().is_empty()
                    || f.license.len() > 128
                    || f.bytes.len() > MAX_OUTPUT_BYTES
                {
                    return None;
                }
                let digest = sha256_hex(f.bytes);
                let ok = f.license == artifact.license
                    && digest == artifact.digest
                    && f.bytes.len() as u64 == artifact.bytes;
                (
                    if ok {
                        Visibility::Public
                    } else {
                        Visibility::Contradicted
                    },
                    f.license.into(),
                    digest,
                )
            }
        };
        Some(Self {
            report: claim.reference(),
            finding,
            target: artifact.target.clone(),
            path: claim.path.clone(),
            revision: claim.revision.clone(),
            license,
            digest,
            observed: at,
        })
    }
}

impl Signed<Observation> {
    pub fn simulated_finding(
        &self,
        observer: &str,
        artifact: &Artifact,
        claim: &Report,
        file: Option<PublicFile<'_>>,
        reported: i64,
        now: i64,
    ) -> Option<PublicFinding> {
        let at = self.body.observed;
        if !self.authentic(observer)
            || !recent(at, now)
            || at < reported
            || Observation::simulate(artifact, claim, file, at)? != self.body
        {
            return None;
        }
        Some(match self.body.finding {
            Visibility::Public => PublicFinding::Confirmed,
            Visibility::Contradicted => {
                PublicFinding::Refuted("trial file or license differs".into())
            }
            Visibility::Unavailable => PublicFinding::Undecided("no trial observation".into()),
        })
    }
}
