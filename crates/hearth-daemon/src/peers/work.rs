//! Check jobs before asking for a lease. Giving one back is a failed attempt.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::Utc;
use hearth_client::api::{Lease, LeaseRequest, PeerLeaseRequest, PeerWorker, SignedManifest};
use hearth_core::RESULT_RULES;
use tokio::time::{Instant, timeout_at};

use super::{ForeignJob, PeerBroker, PeerError, printable};
use crate::broker::{Broker, MAX_SHARED_JOBS, invalid};

/// Bound what we keep while deciding which jobs to ask for.
const MAX_JOB_BYTES: usize = 64 * 1024 * 1024;
const BATCH: usize = 16;

type Checked = BTreeMap<String, (ForeignJob, Vec<f64>)>;

impl ForeignJob {
    /// Account for the answers before downloading the dataset.
    fn bytes_to_keep(&self) -> usize {
        let workload = &self.manifest.workload;
        let items = if workload.verifier.is_some() {
            workload.dataset_items as usize
        } else {
            0
        };
        self.signed
            .manifest
            .len()
            .saturating_add(items.saturating_mul(size_of::<f64>()))
    }
}

/// A checked proposal. The broker must still reserve the quote before handing it on.
#[derive(Debug)]
pub struct PeerWork {
    pub lease: Lease,
    pub signed: SignedManifest,
    /// Only the expected answers for the items of this shard.
    pub answers: Vec<f64>,
}

impl Broker {
    /// Visit one broker for a worker until the given deadline. No database
    /// lock crosses a network call.
    pub async fn ask_peer(
        self: &Arc<Self>,
        domain: &str,
        worker_id: &str,
        offer: &LeaseRequest,
        limit_ncu: f64,
        until: Instant,
    ) -> Result<Option<PeerWork>, PeerError> {
        let mut peer = PeerBroker::new(self.config(), domain)?;
        peer.ends_at = peer.ends_at.min(until);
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
                let most = broker.max_peer_quote(peer, &broker.peer_credit(peer)?, limit_ncu)?;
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
        let mut ask = PeerLeaseRequest {
            offer,
            worker,
            jobs: vec![],
            max_quoted_ncu,
            rules: RESULT_RULES,
        };
        let mut jobs = self.open_jobs().await?;
        jobs.truncate(MAX_SHARED_JOBS);
        // Keep the last quarter of the remaining time for the lease request.
        // A later manifest or dataset must not discard a checked job.
        let check_until = self.ends_at - self.ends_at.saturating_duration_since(Instant::now()) / 4;
        for batch in jobs.chunks(BATCH) {
            let mut checked = Checked::new();
            let mut room = MAX_JOB_BYTES;
            for status in batch {
                if Instant::now() >= check_until {
                    break;
                }
                let Ok(reply) = timeout_at(check_until, self.job(&status.job_id)).await else {
                    break;
                };
                let job = match reply {
                    Ok(job) if job.fits(&ask.offer) => job,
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
                let bytes = job.bytes_to_keep();
                if bytes > MAX_JOB_BYTES {
                    tracing::warn!(peer = self.domain, "skipping a job too large to check");
                    continue;
                }
                if bytes > room {
                    if let Some(work) = self.borrow(&mut ask, checked).await? {
                        return Ok(Some(work));
                    }
                    checked = Checked::new();
                    room = MAX_JOB_BYTES;
                }
                let read = broker.expected_answers(&job.manifest.workload);
                let answers = match timeout_at(check_until, read).await {
                    Err(_) => break,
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
                room -= bytes;
                checked.insert(job.job_id.clone(), (job, answers));
            }
            if let Some(work) = self.borrow(&mut ask, checked).await? {
                return Ok(Some(work));
            }
            if Instant::now() >= check_until {
                return Err(PeerError::TooLong);
            }
        }
        Ok(None)
    }

    async fn borrow(
        &self,
        ask: &mut PeerLeaseRequest,
        mut checked: Checked,
    ) -> Result<Option<PeerWork>, PeerError> {
        if checked.is_empty() {
            return Ok(None);
        }
        ask.jobs = checked.keys().cloned().collect();
        let Some(lease) = self.in_time(self.client.request_lease(ask)).await? else {
            return Ok(None);
        };
        let (job, answers) = checked
            .remove(&lease.job_id)
            .ok_or_else(|| invalid("the peer sent a job we did not ask for"))?;
        job.check_lease(&lease, &ask.offer, ask.max_quoted_ncu, Utc::now())?;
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
