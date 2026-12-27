//! Follow publication of the work our members did for other Guilds (RFC-0008 §7).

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
