//! Other Guilds, as far as this one knows them (RFC-0008).

use std::io;
use std::path::{Path, PathBuf};

use hearth_client::api::{JobStatus, SignedManifest};
use hearth_client::auth::job_id;
use hearth_client::{
    ClientError, CredentialsError, PeerClient, create_broker_key, load_broker_key,
};
use hearth_core::names::is_lower_hex;
use hearth_core::{Identity, JobManifest, SecretKey};
use thiserror::Error;

use crate::broker::{BrokerError, check_price, invalid, read_manifest};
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
    /// This Guild cannot work on the job, or must not.
    #[error(transparent)]
    Job(#[from] BrokerError),
}

/// A job of another Guild that this one could work on.
#[derive(Debug, Clone)]
pub struct ForeignJob {
    pub requester: Identity,
    pub manifest: JobManifest,
    /// Those of its runtimes that this Guild has approved, in the order of the manifest.
    pub runtimes: Vec<String>,
}

/// The broker of a peer, as seen from here.
///
/// Whatever it says may be invented. Its operator chose the words, so show them to
/// people only after removing control characters.
pub struct PeerBroker<'a> {
    config: &'a GuildConfig,
    domain: &'a str,
    client: PeerClient,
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
        })
    }

    /// Jobs that the peer shares and that are not decided yet.
    pub async fn open_jobs(&self) -> Result<Vec<JobStatus>, PeerError> {
        let mut jobs = self.client.jobs().await?;
        jobs.retain(|job| !job.cancelled && job.closed_at.is_none() && job.shards.open > 0);
        Ok(jobs)
    }

    /// Fetch the manifest of a job and check it before anyone works on it.
    pub async fn job(&self, id: &str) -> Result<ForeignJob, PeerError> {
        // The peer chose the ID, and it becomes part of a URL.
        if !is_lower_hex(id, 32) {
            return Err(invalid("the job ID is malformed").into());
        }
        let signed = self.client.manifest(id).await?;
        Ok(check_foreign_job(self.config, self.domain, id, signed)?)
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
