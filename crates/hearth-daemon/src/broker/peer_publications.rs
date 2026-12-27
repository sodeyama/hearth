//! Follow publication of the work our members did for other Guilds (RFC-0008 §7).

use std::sync::Arc;
use std::time::Duration as Timeout;

use chrono::{DateTime, Utc};
use hearth_core::{Finding, PublishTarget};

use crate::peers::printable;
use crate::publication::Publication;
use hearth_client::api::VerifiedOutput;
use hearth_core::{JobManifest, parse_manifest_toml};
use rusqlite::Connection;

use super::{Broker, BrokerError, Result, conflict};
use crate::store::publications::{self, PeerPublication, PublicationState};

mod observe;

/// Everything the operator needs to check a file, including the original promise.
pub struct PeerReport {
    pub job: PeerPublication,
    pub manifest: JobManifest,
    pub parts: Vec<VerifiedOutput>,
}

#[derive(Clone, Copy)]
pub enum PublicationDecision {
    Confirm,
    Reject,
    CloseCase,
}

fn require(db: &Connection, peer: &str, job: &str) -> Result<PeerPublication> {
    publications::get(db, peer, job)?.ok_or(BrokerError::NotFound("peer publication"))
}

impl Broker {
    /// Unfinished jobs and open cases. Read reports one at a time.
    pub fn peer_publications(&self, peer: &str) -> Result<Vec<String>> {
        self.transact(|db| Ok(publications::jobs(db, peer)?))
    }

    pub fn peer_publication(&self, peer: &str, job: &str) -> Result<PeerPublication> {
        self.transact(|db| require(db, peer, job))
    }

    pub fn peer_report(&self, peer: &str, job: &str) -> Result<PeerReport> {
        let (job, signed, parts) = self.transact(|db| {
            Ok((
                require(db, peer, job)?,
                publications::signed(db, job)?,
                publications::parts(db, peer, job)?,
            ))
        })?;
        Ok(PeerReport {
            job,
            manifest: parse_manifest_toml(&signed.manifest)?,
            parts,
        })
    }

    /// An operator can still decide after removing a peer. Their decision
    /// applies only to the version they inspected.
    pub fn decide_peer_publication(
        &self,
        peer: &str,
        job: &str,
        version: u64,
        decision: PublicationDecision,
    ) -> Result<()> {
        use PublicationDecision::{CloseCase, Confirm, Reject};
        use PublicationState::{Case, Confirmed, Dismissed, Pending};

        self.transact(|db| {
            let mut watch = require(db, peer, job)?;
            if watch.version != version {
                return Err(conflict("the publication changed, look at it again"));
            }
            match (watch.state, decision) {
                (Case, CloseCase) => watch.state = Dismissed,
                (Pending, Confirm) if watch.claim.is_some() => {
                    watch.state = Confirmed;
                    watch.problem = None;
                }
                (Pending, Reject) if watch.claim.is_some() => {
                    watch.state = Case;
                    watch.problem = Some("operator rejected the publication".into());
                }
                _ => return Err(conflict("no such report or case to decide")),
            }
            Ok(publications::save(db, &watch)?)
        })
    }
}

impl PeerReport {
    /// Use the target and license the requester signed, never those in the status.
    fn publication(&self) -> Result<Publication> {
        let target = PublishTarget::parse(&self.manifest.artifact.publish_target)
            .ok_or_else(|| conflict("no publication target"))?;
        let claim = self
            .job
            .claim
            .as_ref()
            .ok_or_else(|| conflict("no publication report"))?;
        Ok(Publication {
            target,
            license: self.manifest.metadata.license.clone(),
            revision: claim.revision.clone(),
            path: claim.path.clone(),
            sha256: claim.sha256.clone(),
            size: self.parts.iter().map(|part| part.size).sum(),
        })
    }
}

impl Broker {
    /// Download the file once for the current version. Ignore the result if
    /// the peer corrected the report or the operator decided during the check.
    pub async fn check_peer_publication(
        self: &Arc<Self>,
        peer: &str,
        job: &str,
        now: DateTime<Utc>,
    ) -> Result<PeerPublication> {
        let (domain, id) = (peer.to_owned(), job.to_owned());
        let report = self
            .on_disk(move |broker, _| broker.peer_report(&domain, &id))
            .await?;
        if report.job.state != PublicationState::Pending || report.job.claim.is_none() {
            return Ok(report.job);
        }

        let publication = report.publication()?;
        let check = self.publications.check_parts(&publication, &report.parts);
        let finding = if self.config.policy.check_publications {
            tokio::time::timeout(Timeout::from_secs(1200), check)
                .await
                .unwrap_or_else(|_| Ok(Finding::Undecided("the download took too long".into())))
        } else {
            Ok(Finding::Undecided(
                "an operator has to check this publication".into(),
            ))
        };

        let job = report.job;
        self.on_disk(move |broker, _| {
            broker.transact(|db| {
                let mut saved = require(db, &job.peer, &job.job_id)?;
                if saved.version != job.version || saved.state != PublicationState::Pending {
                    return Ok(saved);
                }
                match finding {
                    Ok(Finding::Confirmed) => {
                        saved.state = PublicationState::Confirmed;
                        saved.problem = None;
                    }
                    Err(problem) => saved.open_case(printable(&problem)),
                    Ok(Finding::Refuted(problem))
                        if saved.deadline.is_some_and(|end| now > end) =>
                    {
                        saved.open_case(printable(&problem));
                    }
                    Ok(Finding::Undecided(problem) | Finding::Refuted(problem)) => {
                        saved.problem = Some(printable(&problem));
                    }
                }
                publications::save(db, &saved)?;
                require(db, &job.peer, &job.job_id)
            })
        })
        .await
    }
}
