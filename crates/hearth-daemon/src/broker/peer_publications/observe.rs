//! What a signed job status proves. Never take a new target or license from it.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use hearth_client::api::{MAX_OUTPUT_BYTES, PeerJobStatus};
use hearth_core::{
    PublishTarget,
    names::{is_file_path, is_lower_hex},
};

use super::{PeerReport, TO_CLOSE, require};
use crate::broker::{Broker, Result};
use crate::peers::{PeerBroker, printable};
use crate::store::publications::{self, PeerPublication, PublicationState};

impl PeerPublication {
    pub(super) fn open_case(&mut self, problem: impl Into<String>) {
        self.state = PublicationState::Case;
        self.problem = Some(problem.into());
    }

    fn check_time(&mut self, asked: DateTime<Utc>, received: DateTime<Utc>, answered: bool) {
        if self.state != PublicationState::Pending {
            return;
        }
        if let Some(end) = self.deadline {
            if answered && asked > end && self.claim.is_none() {
                self.open_case("no publication by the deadline");
            }
        } else if received >= self.first_at + TO_CLOSE {
            self.open_case("no closed job within 90 days of the first delivery");
        }
    }
}

impl PeerReport {
    /// Only a closed job has a list. It can precede assembly of the artifact.
    fn observe(
        &mut self,
        status: PeerJobStatus,
        now: DateTime<Utc>,
    ) -> std::result::Result<(), &'static str> {
        let job = status.job;
        let Some(closed) = job.closed_at else {
            if self.job.deadline.is_some() {
                return Err("a closed job reopened");
            }
            return Ok(());
        };
        let parts = status
            .verified_outputs
            .ok_or("a closed job has no list of verified outputs")?;
        let count = self.manifest.shard_count();
        if job.shards.open != 0
            || job.shards.verified as usize != parts.len()
            || parts.len() > count as usize
            || !parts.is_sorted_by(|a, b| a.shard_index < b.shard_index)
            || parts.iter().any(|p| {
                p.shard_index >= count
                    || p.size == 0
                    || p.size > MAX_OUTPUT_BYTES as u64
                    || !is_lower_hex(&p.sha256, 64)
            })
        {
            return Err("invalid list of verified outputs");
        }
        let limit = self.job.first_at + TO_CLOSE;
        if closed > limit || (self.job.deadline.is_none() && now > limit) {
            return Err("no closed job within 90 days of the first delivery");
        }
        if self.job.deadline.is_some() && parts != self.parts {
            return Err("the list of verified outputs changed");
        }
        self.parts = parts;
        let window = Duration::hours(self.manifest.artifact.publication_deadline_hours.into());
        let latest = self.job.deadline.unwrap_or(now + window);
        let end = job.escrow.deadline.map_or(latest, |d| d.min(latest));
        self.job.deadline = Some(end);
        if self.parts.is_empty() {
            self.job.state = PublicationState::Confirmed;
            return Ok(());
        }
        if let Some(claim) = &job.escrow.claim {
            let reported = status.reported_at.ok_or("no time of publication")?;
            if reported > end || reported < closed {
                return Err("publication outside the agreed window");
            }
            let target = PublishTarget::parse(&self.manifest.artifact.publish_target);
            if !target.is_some_and(|t| t.accepts_revision(&claim.revision))
                || !is_file_path(&claim.path)
                || !is_lower_hex(&claim.sha256, 64)
                || job.artifact_sha256.as_ref() != Some(&claim.sha256)
            {
                return Err("invalid publication report");
            }
        } else if status.reported_at.is_some() {
            return Err("publication time without a report");
        }
        if self.job.claim != job.escrow.claim || self.job.reported_at != status.reported_at {
            self.job.problem = None;
            self.job.refuted = None;
        } else if let Some(problem) = self.job.refuted.take() {
            self.job.open_case(problem);
        }
        self.job.claim = job.escrow.claim;
        self.job.reported_at = status.reported_at;
        Ok(())
    }
}

impl Broker {
    /// Fetch one status outside the transaction. An unreachable broker cannot
    /// postpone closure or publication. It cannot erase a report either.
    pub async fn refresh_peer_publication(
        self: &Arc<Self>,
        domain: &str,
        job: &str,
        now: DateTime<Utc>,
    ) -> Result<PeerPublication> {
        let start = tokio::time::Instant::now();
        let (peer, id) = (domain.to_owned(), job.to_owned());
        let mut report = self
            .on_disk(move |broker, _| broker.peer_report(&peer, &id))
            .await?;
        if report.job.state != PublicationState::Pending {
            return Ok(report.job);
        }
        let first_list = report.job.deadline.is_none();
        let reply = match PeerBroker::new(self.config(), domain) {
            Ok(client) => client.status(job).await,
            Err(err) => Err(err),
        };
        // We first see the list when the answer arrives. A poll sent before
        // the deadline cannot rule out a later report even if it returns late.
        let received = now + start.elapsed();
        let answered = reply.is_ok();
        match reply {
            Ok(status) => {
                report.job.status_error = None;
                if let Err(problem) = report.observe(status, received) {
                    report.job.open_case(problem);
                }
            }
            Err(err) => report.job.status_error = Some(printable(&err.to_string())),
        }
        report.job.check_time(now, received, answered);
        self.on_disk(move |broker, _| {
            broker.transact(|db| {
                let mut seen = report.job;
                let saved = require(db, &seen.peer, &seen.job_id)?;
                if saved.version != seen.version {
                    return Ok(saved);
                }
                if first_list && seen.deadline.is_some() {
                    publications::keep(db, &seen, &report.parts)?;
                    if publications::missing(db, &seen)? {
                        seen.open_case("a paid text is missing from the list");
                    }
                }
                publications::save(db, &seen)?;
                require(db, &seen.peer, &seen.job_id)
            })
        })
        .await
    }
}
