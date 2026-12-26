//! Other Guilds, as far as this one knows them (RFC-0008).

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;

use hearth_client::api::{JobStatus, SignedManifest};
use hearth_client::auth::job_id;
use hearth_client::{
    ClientError, CredentialsError, PeerClient, create_broker_key, load_broker_key,
};
use hearth_core::names::is_lower_hex;
use hearth_core::{GuildAccount, Identity, JobManifest, SecretKey};
use thiserror::Error;
use tokio::time::{Instant, timeout_at};

use crate::broker::{Broker, BrokerError, check_price, invalid, read_manifest};
use crate::config::GuildConfig;

/// Why nothing was learned from a peer.
#[derive(Debug, Error)]
pub enum PeerError {
    #[error("no [[peers]] entry for '{0}'")]
    Unknown(String),
    #[error("the [[peers]] entry for '{0}' does not say where its broker is")]
    NoBroker(String),
    #[error(transparent)]
    Key(#[from] CredentialsError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("the peer took too long, so this visit is over")]
    TooLong,
    #[error("account visit reached its size limit, run peer sync again to resume")]
    AccountLimit,
    /// The account could not be verified or saved.
    #[error(transparent)]
    Account(BrokerError),
    /// This Guild cannot work on the job, or must not.
    #[error(transparent)]
    Job(#[from] BrokerError),
}

impl PeerError {
    /// Whether to stop asking this peer for now, as opposed to looking at its next job.
    #[must_use]
    pub fn ends_visit(&self) -> bool {
        match self {
            Self::Client(err) => err.is_transient(),
            Self::Job(_) => false,
            Self::Unknown(_)
            | Self::NoBroker(_)
            | Self::Key(_)
            | Self::TooLong
            | Self::AccountLimit
            | Self::Account(_) => true,
        }
    }
}

/// A job of another Guild that this one could work on.
#[derive(Debug, Clone)]
pub struct ForeignJob {
    pub requester: Identity,
    pub manifest: JobManifest,
    /// Those of its runtimes that this Guild has approved, in the order of the manifest.
    pub runtimes: Vec<String>,
}

/// How long one visit to a peer may take.
const MAX_VISIT: Duration = Duration::from_secs(5 * 60);
/// A peer can sign an endless stream of work we have never heard of.
const MAX_ACCOUNT_VISIT_BYTES: usize = 64 * 1024 * 1024;

/// A visit to the broker of a peer.
///
/// Whatever it says may be invented. Its operator chose the words, so show them to
/// people only after removing control characters. The visit ends in time, even if the
/// peer lists more jobs than anyone could look at.
pub struct PeerBroker<'a> {
    config: &'a GuildConfig,
    domain: &'a str,
    client: PeerClient,
    ends_at: Instant,
    account_bytes: usize,
}

impl<'a> PeerBroker<'a> {
    pub fn new(config: &'a GuildConfig, domain: &str) -> Result<Self, PeerError> {
        let peer = config
            .peer(domain)
            .ok_or_else(|| PeerError::Unknown(domain.to_string()))?;
        let url = peer
            .broker
            .as_deref()
            .ok_or_else(|| PeerError::NoBroker(domain.to_string()))?;
        let key = broker_key(&config.data_dir)?;
        Ok(Self {
            config,
            domain: &peer.domain,
            client: PeerClient::new(url, &peer.domain, &peer.public_key, &config.domain, key)?,
            ends_at: Instant::now() + MAX_VISIT,
            account_bytes: MAX_ACCOUNT_VISIT_BYTES,
        })
    }

    /// End the visit this long from now, instead of after five minutes.
    #[must_use]
    pub fn max_visit(mut self, limit: Duration) -> Self {
        self.ends_at = Instant::now() + limit;
        self
    }

    /// Bound the sum of signed account bodies accepted in one sync.
    #[must_use]
    pub fn max_account_bytes(mut self, bytes: usize) -> Self {
        self.account_bytes = bytes;
        self
    }

    async fn in_time<T>(
        &self,
        answer: impl Future<Output = Result<T, ClientError>>,
    ) -> Result<T, PeerError> {
        match timeout_at(self.ends_at, answer).await {
            Ok(answer) => Ok(answer?),
            Err(_) => Err(PeerError::TooLong),
        }
    }

    /// Ask again even after a short page. Its last entry can be all that fit.
    /// Each transaction ends before the next request starts.
    pub async fn sync_account(&self, broker: &Arc<Broker>) -> Result<GuildAccount, PeerError> {
        let mut remaining = self.account_bytes;
        let mut after = self
            .local_account(broker, |broker, peer| {
                let known = broker.received_account(peer)?;
                Ok(known.map_or(0, |(_, account)| account.number))
            })
            .await?;
        loop {
            if Instant::now() >= self.ends_at {
                return Err(PeerError::TooLong);
            }
            let (page, bytes) = self.in_time(self.client.account_with_size(after)).await?;
            remaining = remaining
                .checked_sub(bytes)
                .ok_or(PeerError::AccountLimit)?;
            let end = self
                .local_account(broker, move |broker, peer| {
                    broker.follow_account(peer, page, Utc::now())
                })
                .await?;
            // An in-flight transaction always finishes, even at the deadline.
            if Instant::now() >= self.ends_at {
                return Err(PeerError::TooLong);
            }
            if end.number == after {
                return Ok(end);
            }
            after = end.number;
        }
    }

    async fn local_account<T: Send + 'static>(
        &self,
        broker: &Arc<Broker>,
        work: impl FnOnce(&Broker, &str) -> Result<T, BrokerError> + Send + 'static,
    ) -> Result<T, PeerError> {
        let broker = Arc::clone(broker);
        let domain = self.domain.to_owned();
        tokio::task::spawn_blocking(move || work(&broker, &domain))
            .await
            .map_err(|err| PeerError::Account(io::Error::other(err).into()))?
            .map_err(PeerError::Account)
    }

    /// Jobs that the peer shares and that are not decided yet, each of them once.
    pub async fn open_jobs(&self) -> Result<Vec<JobStatus>, PeerError> {
        let mut jobs = self.in_time(self.client.jobs()).await?;
        let mut seen = HashSet::new();
        jobs.retain(|job| {
            let open = !job.cancelled && job.closed_at.is_none() && job.shards.open > 0;
            open && seen.insert(job.job_id.clone())
        });
        Ok(jobs)
    }

    /// Fetch the manifest of a job and check it before anyone works on it.
    pub async fn job(&self, id: &str) -> Result<ForeignJob, PeerError> {
        // The peer chose the ID, and it becomes part of a URL.
        if !is_lower_hex(id, 32) {
            return Err(invalid("the job ID is malformed").into());
        }
        let signed = self.in_time(self.client.manifest(id)).await?;
        Ok(check_foreign_job(self.config, self.domain, id, signed)?)
    }
}

impl Broker {
    /// Send the receipt on file. Only a decision about that exact receipt can
    /// end the wait. A refusal leaves the cost of the delivery on the books.
    pub async fn submit_delivery(
        self: &Arc<Self>,
        domain: &str,
        lease_id: &str,
    ) -> Result<(), PeerError> {
        let peer = PeerBroker::new(self.config(), domain)?;
        let id = lease_id.to_owned();
        let receipt = peer
            .local_account(self, move |broker, peer| broker.pending_delivery(peer, &id))
            .await?;
        let answer = peer.in_time(peer.client.submit_receipt(&receipt)).await;
        if let Err(PeerError::Client(ClientError::Refused { status, .. })) = &answer
            && status.is_client_error()
        {
            peer.local_account(self, move |broker, peer| {
                broker.refused_delivery(peer, &receipt.lease_id)
            })
            .await?;
        }
        answer
    }
}

/// What a Guild wants to know before it works on a job of `guild` (RFC-0008 §4.2).
///
/// Whether the expected answers can be read shows only after a download, so that is
/// left to whoever asks for a lease.
fn check_foreign_job(
    config: &GuildConfig,
    guild: &str,
    id: &str,
    signed: SignedManifest,
) -> Result<ForeignJob, BrokerError> {
    let SignedManifest {
        manifest: text,
        signature,
        requester,
    } = signed;
    // Only their own Guild can vouch for someone.
    if requester.guild_domain != guild {
        return Err(invalid(format!(
            "'{}' is not a member of {guild}",
            requester.canonical_id()
        )));
    }
    let manifest = read_manifest(guild, &requester, &text, &signature)?;
    if job_id(guild, &requester.canonical_id(), &text) != id {
        return Err(invalid("the manifest belongs to another job"));
    }
    if !manifest.scheduling.peers {
        return Err(invalid("the requester did not open the job to peers"));
    }
    check_price(&config.policy, &manifest)?;
    let approved = &config.approved_runtimes;
    let offered = manifest.workload.runtimes.iter();
    let runtimes: Vec<_> = offered
        .filter(|name| approved.contains(name))
        .cloned()
        .collect();
    if runtimes.is_empty() {
        return Err(invalid("none of its runtimes is approved by this Guild"));
    }
    Ok(ForeignJob {
        requester,
        manifest,
        runtimes,
    })
}

/// The key with which this broker speaks to others.
///
/// Peers know the Guild by it. If it is lost, a new one must not take its place in
/// passing, because nobody would notice until all of them refuse it.
pub fn broker_key(data_dir: &Path) -> Result<SecretKey, CredentialsError> {
    let path = key_path(data_dir);
    load_broker_key(&path).map_err(|err| {
        if is_missing(&err) {
            let hint = "not found. If peers know this Guild already, restore the file. \
                        Otherwise create a key with `hearthd peer key`";
            CredentialsError::Io(path, io::Error::new(io::ErrorKind::NotFound, hint))
        } else {
            err
        }
    })
}

/// Like [`broker_key`], but create the key if there is none.
pub fn create_missing_broker_key(data_dir: &Path) -> Result<SecretKey, CredentialsError> {
    let path = key_path(data_dir);
    match load_broker_key(&path) {
        Err(err) if is_missing(&err) => {}
        loaded => return loaded,
    }
    let io_error = |err| CredentialsError::Io(path.clone(), err);
    std::fs::create_dir_all(data_dir).map_err(io_error)?;
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|err| io_error(io::Error::other(err.to_string())))?;
    let key = SecretKey::from_seed(seed);
    create_broker_key(&path, &key)?;
    tracing::info!("created a new key in {}", path.display());
    Ok(key)
}

fn key_path(data_dir: &Path) -> PathBuf {
    data_dir.join("broker.key")
}

fn is_missing(err: &CredentialsError) -> bool {
    matches!(err, CredentialsError::Io(_, err) if err.kind() == io::ErrorKind::NotFound)
}
