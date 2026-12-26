//! Check jobs before asking for a lease. Giving one back is a failed attempt.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::Utc;
use hearth_client::api::{Lease, LeaseRequest, PeerLeaseRequest, PeerWorker, SignedManifest};
use hearth_core::RESULT_RULES;
use tokio::time::{Instant, timeout_at};

use super::{PeerBroker, PeerError, printable};
use crate::broker::{Broker, MAX_SHARED_JOBS, invalid};

/// Bound what we keep while deciding which jobs to ask for.
const MAX_JOB_BYTES: usize = 64 * 1024 * 1024;

/// A checked proposal. The broker must still reserve the quote before handing it on.
#[derive(Debug)]
pub struct PeerWork {
    pub lease: Lease,
    pub signed: SignedManifest,
    /// Only the expected answers for the items of this shard.
    pub answers: Vec<f64>,
}

impl Broker {
    /// Visit one broker for a worker. No database lock crosses a network call.
    pub async fn ask_peer(
        self: &Arc<Self>,
        domain: &str,
        worker_id: &str,
        offer: &LeaseRequest,
        limit_ncu: f64,
    ) -> Result<Option<PeerWork>, PeerError> {
        let peer = PeerBroker::new(self.config(), domain)?;
        let Some((config, _)) = self.peer(domain) else {
            return Err(PeerError::Unknown(domain.into()));
        };
        if config.closing {
            return Ok(None);
        }
        let mut offer = offer.clone();
        let approved = &self.config().approved_runtimes;
        let mut seen = std::collections::HashSet::new();
        offer
            .runtimes
            .retain(|name| approved.contains(name) && seen.insert(name.clone()));
        let mut kinds = std::collections::HashSet::new();
        offer.primitives.retain(|kind| kinds.insert(*kind));
        if offer.runtimes.is_empty() {
            return Ok(None);
        }
        let id = worker_id.to_owned();
        let (identity, most) = peer
            .local_account(self, move |broker, peer| {
                let identity = broker.identity(&id)?;
                let most = broker.peer_credit(peer)?.max_quote(limit_ncu)?;
                Ok((identity, most))
            })
            .await?;
        if most <= 0.0 {
            return Ok(None);
        }
        let worker = PeerWorker {
            handle: identity.handle,
            public_key: identity.public_key,
        };
        peer.choose(self, worker, offer, most).await
    }
}

impl PeerBroker<'_> {
    async fn choose(
        &self,
        broker: &Broker,
        worker: PeerWorker,
        offer: LeaseRequest,
        max_quoted_ncu: f64,
    ) -> Result<Option<PeerWork>, PeerError> {
        let mut checked = BTreeMap::new();
        let mut room = MAX_JOB_BYTES;
        for status in self.open_jobs().await?.into_iter().take(MAX_SHARED_JOBS) {
            if Instant::now() >= self.ends_at {
                return Err(PeerError::TooLong);
            }
            let job = match self.job(&status.job_id).await {
                Ok(job) if job.fits(&offer) => job,
                Ok(_) => continue,
                Err(err) if err.ends_visit() => return Err(err),
                Err(err) => {
                    tracing::warn!(
                        peer = self.domain,
                        "skipping job: {}",
                        printable(&err.to_string())
                    );
                    continue;
                }
            };
            let read = broker.expected_answers(&job.manifest.workload);
            let answers = match timeout_at(self.ends_at, read).await {
                Err(_) => return Err(PeerError::TooLong),
                Ok(Err(err)) => {
                    tracing::warn!(
                        peer = self.domain,
                        "skipping dataset: {}",
                        printable(&err.to_string())
                    );
                    continue;
                }
                Ok(Ok(answers)) => answers,
            };
            let bytes = job.signed.manifest.len() + std::mem::size_of_val(answers.as_slice());
            let Some(left) = room.checked_sub(bytes) else {
                break;
            };
            room = left;
            checked.insert(job.job_id.clone(), (job, answers));
        }
        if checked.is_empty() {
            return Ok(None);
        }
        let ask = PeerLeaseRequest {
            offer,
            worker,
            jobs: checked.keys().cloned().collect(),
            max_quoted_ncu,
            rules: RESULT_RULES,
        };
        let Some(lease) = self.in_time(self.client.request_lease(&ask)).await? else {
            return Ok(None);
        };
        let (job, answers) = checked
            .remove(&lease.job_id)
            .ok_or_else(|| invalid("the peer sent a job we did not ask for"))?;
        job.check_lease(&lease, &ask.offer, max_quoted_ncu, Utc::now())?;
        let answers = if job.manifest.workload.verifier.is_some() {
            answers[lease.items_start as usize..lease.items_end as usize].to_vec()
        } else {
            vec![]
        };
        Ok(Some(PeerWork {
            lease,
            signed: job.signed,
            answers,
        }))
    }
}
