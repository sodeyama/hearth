//! Broker operations. Each one is a single SQLite transaction.

use std::collections::btree_map::{BTreeMap, Entry};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use chrono::{DateTime, Duration, SubsecRound, Utc};
use hearth_client::CredentialsError;
use hearth_client::api::{
    EscrowView, JobStatus, Lease, LeaseRequest, MemberStatus, PeerJobStatus, PeerLeaseRequest,
    PublicationClaim, SignedManifest, SubmitJob, VerifiedOutput,
};
use hearth_client::auth::{MAX_CLOCK_SKEW_MS, job_id, manifest_payload};
use hearth_core::{
    Account, AccountError, AuditMethod, AuditWindow, EscrowStatus, EscrowTerms, Finding,
    GenerationParams, Guild, Identity, JobManifest, LeaseOutcome, LedgerError, LedgerPolicy,
    ManifestError, PublishTarget, ReportVerdict, SecretKey, ShardEncoder, ShardReceipt,
    ShardVerifier, SignedAccount, Standing, Submission, Verdict, WorkloadPrimitive, WorkloadSpec,
    draw_sample, judge_report, most_tokens, names::is_file_path, outlasts_job, parse_manifest_toml,
    verify_signature,
};
use rusqlite::{Connection, TransactionBehavior};
use thiserror::Error;

use crate::config::{BrokerPolicy, ConfigError, GuildConfig, PeerConfig};
use crate::inputs::{InputError, InputStore};
use crate::outputs::OutputStore;
use crate::peers::broker_key;
use crate::publication::{Publication, PublicationChecker};
use crate::store::{
    self, Candidate, ClaimRow, EscrowRow, Job, LeaseRow, LeaseState, Member, Offers, Phase, Shard,
    ShardRef,
};

mod accounts;
mod audit_pool;
pub use audit_pool::AuditPool;
mod admission;
mod authority;
mod borrowed;
mod devices;
mod displays;
mod introductions;
pub use managed::{ScopedOffer, ScopedPull};
mod managed;
#[cfg(test)]
mod owner_trial;
mod peer_check;
mod peer_publications;
mod relay;
mod reports;

pub use peer_check::PeerCheck;
pub use peer_publications::{PeerReport, PublicationDecision};

/// How long a worker is kept away from work that it gave up too often. Others
/// have this long to take it first.
const COOL_DOWN: Duration = Duration::hours(1);
/// Whoever had no lease for this long is not there to take anything.
const ALONE_AFTER: Duration = Duration::days(1);

/// Members who asked for work within this time can be expected to score a text.
const AWAKE_FOR: Duration = Duration::days(1);
/// How long a peer that gave up too many texts of a requester gets no more of them to score.
const NO_SCORES_FOR: Duration = Duration::days(1);

/// How many unused outputs are deleted at once, while everybody else waits.
const MAX_DELETED: u32 = 1_000;

/// How many jobs a peer gets to see at once. It has to fetch the manifest of each.
pub(crate) const MAX_SHARED_JOBS: usize = 1_000;
/// A page of an account, unless a single entry needs more space.
const MAX_ACCOUNT_BYTES: usize = 4 * 1024 * 1024;

const NO_OUTPUT: &str = "upload the output named in the receipt first";

/// How long after it was signed the broker acts on a request.
const MAX_REQUEST_AGE: Duration = Duration::milliseconds(MAX_CLOCK_SKEW_MS);

/// The broker remembers refused requests with a timestamp up to this far ahead...
const MAX_LEAD: Duration = Duration::days(1);
/// ...and not more than this many of one member, because each stays until its time has
/// passed.
const MAX_EARLY_REQUESTS: u32 = 10_000;

/// A request whose signature is known to be good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedRequest {
    /// Digest of what was signed. A copy has the same one, no matter how its headers are
    /// written.
    pub sha256: String,
    pub signed_at: DateTime<Utc>,
}

/// Why the broker did not do what it was asked.
#[derive(Debug, Error)]
pub enum BrokerError {
    /// A copy may already have succeeded. This refusal proves nothing to a peer.
    #[error(transparent)]
    Uncertain(Box<BrokerError>),
    #[error("{0}")]
    Unauthorized(String),
    #[error("unknown {0}")]
    NotFound(&'static str),
    /// The request itself is wrong and will never succeed.
    #[error("{0}")]
    Invalid(String),
    /// The request conflicts with the current state.
    #[error("{0}")]
    Conflict(String),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Ledger(#[from] LedgerError),
    #[error("account of a peer: {0}")]
    Account(#[from] AccountError),
    #[error("dataset: {0}")]
    Inputs(#[from] InputError),
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("storage error: {0}")]
    Storage(#[from] io::Error),
}

type Result<T> = std::result::Result<T, BrokerError>;

pub(crate) fn invalid(message: impl Into<String>) -> BrokerError {
    BrokerError::Invalid(message.into())
}

fn conflict(message: impl Into<String>) -> BrokerError {
    BrokerError::Conflict(message.into())
}

/// A report that has to be looked at, as it was when the check began.
#[derive(Debug, Clone)]
pub struct DueCheck {
    job_id: String,
    claim: ClaimRow,
    publication: Publication,
}

/// What others found wrong with the work of a member or a peer, and what may be wrong as
/// well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseFile {
    pub open_cases: u32,
    /// The workers of a peer whom the open cases are about, and since when.
    pub workers: Vec<(String, DateTime<Utc>)>,
    /// Closed cases included, the latest first.
    pub lost: Vec<LostVerdict>,
    /// Jobs with results of theirs that count without an audit, and how many there are.
    pub unaudited: Vec<(String, u32)>,
}

/// Open work and the two directions of an account. All amounts are lifetime totals
/// except for quotes of leases still in hand.
#[derive(Debug, Clone)]
pub struct PeerStatus {
    pub open_shards: u32,
    pub open_cases: u32,
    /// Publication cases stop work in the other direction.
    pub publication_cases: u64,
    pub pending_publications: u64,
    pub owed_ncu: f64,
    /// Latest number and total signed by the peer, if it ever answered.
    pub received: Option<(u64, f64)>,
    /// Shards of theirs we hold or await a verdict on.
    pub working: u64,
    pub held_ncu: f64,
    pub delivered_ncu: f64,
    pub written_off_ncu: f64,
    /// Per member, before decay.
    pub earnings: Vec<(String, f64)>,
}

/// A result that others contradicted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostVerdict {
    pub job_id: String,
    pub shard_index: u32,
    pub worker_id: String,
    pub handed_in_at: DateTime<Utc>,
    /// Whether it was a score of somebody else's output.
    pub scored: bool,
    /// Whether there was no verdict in the end, so that nobody is blamed.
    pub is_undecided: bool,
    /// The output that this worker wrote or scored.
    pub output_sha256: String,
}

/// Whoever asks for a lease.
struct Applicant<'a> {
    worker: &'a Identity,
    /// Whom the lease counts for, see [`LeaseRow::holder`].
    holder: &'a str,
    is_trusted: bool,
    /// Requesters of whose texts they gave up too many to get more of them.
    let_down: HashSet<String>,
    /// What the peer accepts and who at home could check its work.
    peer: Option<(&'a PeerLeaseRequest, &'a Offers)>,
}

/// One Guild's broker.
pub struct Broker {
    operation: Option<authority::Operator>,
    config: GuildConfig,
    peer_limits: BTreeMap<String, f64>,
    pub(crate) outgoing: BTreeMap<String, tokio::sync::Notify>,
    /// Set if there are peers.
    key: Option<SecretKey>,
    pub(crate) control_key: Option<SecretKey>,
    ledger: LedgerPolicy,
    db: Mutex<Connection>,
    capacity_clock: Mutex<managed::directory::Clock>,
    outputs: OutputStore,
    inputs: InputStore,
    /// Held while downloading. Members share the broker's memory and network.
    downloading: tokio::sync::Mutex<()>,
    publications: PublicationChecker,
    /// Wakes whoever checks publications.
    reported: tokio::sync::Notify,
    pub(crate) peer_reported: tokio::sync::Notify,
    /// Uniform samples in `[0, 1)` that decide which shards are audited.
    dice: Box<dyn Fn() -> io::Result<f64> + Send + Sync>,
}

impl Broker {
    /// Open the Guild's state, creating it on first use.
    pub fn open(config: GuildConfig) -> std::result::Result<Self, OpenError> {
        Self::with_dice(config, secure_sample)
    }

    /// Like [`Broker::open`], with a chosen source of audit decisions.
    pub fn with_dice(
        config: GuildConfig,
        dice: impl Fn() -> io::Result<f64> + Send + Sync + 'static,
    ) -> std::result::Result<Self, OpenError> {
        let ledger = config.ledger_policy()?;
        config.check_peers()?;
        crate::create_guild_dir(&config.data_dir)?;
        // A Guild without peers needs no key.
        let mut key = None;
        if !config.peers.is_empty() {
            let own = broker_key(&config.data_dir)?;
            let same = |peer: &&PeerConfig| peer.public_key == own.public_key();
            if let Some(peer) = config.peers.iter().find(same) {
                return Err(ConfigError::Invalid(format!(
                    "peer '{}': this is the key of our own broker",
                    peer.domain
                ))
                .into());
            }
            key = Some(own);
        }
        let db = store::open(&config.data_dir.join("guild.db"))?;
        if !store::introductions::manual(&db, &config)? {
            return Err(ConfigError::Invalid(
                "manual peers conflict with a signed introduction".to_owned(),
            )
            .into());
        }
        for peer in &config.peers {
            if store::devices::member_key(&db, &peer.public_key)? {
                return Err(ConfigError::Invalid(format!(
                    "peer '{}': this key belongs to a local member",
                    peer.domain
                ))
                .into());
            }
            if store::devices::control_key(&db, &peer.public_key)? {
                return Err(ConfigError::Invalid(format!(
                    "peer '{}': this key is reserved for private control",
                    peer.domain
                ))
                .into());
            }
        }
        if let Some(own) = &key
            && store::devices::control_key(&db, &own.public_key())?
        {
            return Err(ConfigError::Invalid(
                "the broker key is reserved for private control".to_owned(),
            )
            .into());
        }
        let inputs = InputStore::new(config.data_dir.clone())?;
        Ok(Self {
            operation: None,
            inputs: inputs.max_dataset_bytes(config.policy.max_dataset_bytes),
            downloading: tokio::sync::Mutex::new(()),
            publications: PublicationChecker::new().map_err(InputError::from)?,
            reported: tokio::sync::Notify::new(),
            peer_reported: tokio::sync::Notify::new(),
            db: Mutex::new(db),
            capacity_clock: Mutex::default(),
            outputs: OutputStore::open(config.data_dir.join("outputs"))?,
            ledger,
            control_key: None,
            peer_limits: config
                .peers
                .iter()
                .filter_map(|p| Some((p.domain.clone(), p.credit_limit_ncu?)))
                .collect(),
            outgoing: config
                .peers
                .iter()
                .filter(|peer| peer.broker.is_some())
                .map(|peer| (peer.domain.clone(), tokio::sync::Notify::new()))
                .collect(),
            config,
            key,
            dice: Box::new(dice),
        })
    }

    /// Look for publications on other servers than the real hosts.
    #[must_use]
    pub fn with_publications(mut self, publications: PublicationChecker) -> Self {
        self.publications = publications;
        self
    }

    /// Take datasets from another place than the Hugging Face hub.
    #[must_use]
    pub fn with_inputs(mut self, inputs: InputStore) -> Self {
        self.inputs = inputs;
        self
    }

    #[must_use]
    pub fn config(&self) -> &GuildConfig {
        &self.config
    }

    fn wake_sender(&self, peer: &str) {
        if let Some(sender) = self.outgoing.get(peer) {
            sender.notify_one();
        }
    }

    pub(crate) fn visits_peers(&self) -> bool {
        !self.peer_limits.is_empty()
    }

    /// A peer, and our key for answers to it.
    pub(crate) fn peer(&self, domain: &str) -> Option<(&PeerConfig, &SecretKey)> {
        self.config.peer(domain).zip(self.key.as_ref())
    }

    fn transact<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        // A panic rolls its transaction back, so a poisoned lock is still usable.
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = work(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Act on a request, but not on its copies (RFC-0002 §7.1). For those, `copy` finds
    /// an answer and changes nothing.
    ///
    /// The broker remembers a request that it refused as well. Its copy could otherwise
    /// succeed later, when nobody expects it.
    fn once<T>(
        &self,
        request: &SignedRequest,
        now: DateTime<Utc>,
        work: impl FnOnce(&Connection) -> Result<T>,
        copy: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<T> {
        self.once_clock(
            request,
            || now,
            |db, duplicate, _| {
                if duplicate { copy(db) } else { work(db) }
            },
        )
    }

    fn once_clock<T>(
        &self,
        request: &SignedRequest,
        clock: impl FnOnce() -> DateTime<Utc>,
        execute: impl FnOnce(&Connection, bool, DateTime<Utc>) -> Result<T>,
    ) -> Result<T> {
        let uncertain = |err| BrokerError::Uncertain(Box::new(err));
        self.transact(|db| {
            let now = clock();
            if now - request.signed_at > MAX_REQUEST_AGE {
                return Ok(Err(uncertain(BrokerError::Unauthorized(
                    "the request took too long to arrive".to_string(),
                ))));
            }
            if !store::insert_request(db, &request.sha256, request.signed_at)? {
                return Ok(execute(db, true, now).map_err(uncertain));
            }
            db.execute_batch("SAVEPOINT work")?;
            let result = execute(db, false, now);
            if result.is_err() {
                db.execute_batch("ROLLBACK TO work")?;
            }
            Ok(result)
        })?
    }

    /// Remember a request that was refused because its timestamp is too far ahead. A copy
    /// would be good when that time comes.
    pub fn remember_early(
        &self,
        member_id: &str,
        request: &SignedRequest,
        now: DateTime<Utc>,
    ) -> Result<()> {
        if request.signed_at - now > MAX_LEAD {
            return Ok(());
        }
        self.transact(|db| {
            if store::early_requests_of(db, member_id)? < MAX_EARLY_REQUESTS {
                store::insert_early_request(db, &request.sha256, request.signed_at, member_id)?;
            }
            Ok(())
        })
    }

    // ---- Members ----------------------------------------------------------

    /// Register a member. The Guild vouches for them from now on.
    pub fn add_member(&self, identity: Identity, now: DateTime<Utc>) -> Result<()> {
        self.transact(|db| self.register_member(db, identity, now))
    }

    fn register_member(
        &self,
        db: &Connection,
        identity: Identity,
        now: DateTime<Utc>,
    ) -> Result<()> {
        check_identity(&self.config.domain, &identity)?;
        if !store::devices::members_home(db, &self.config.domain)?
            || db.query_row(
                "SELECT EXISTS(SELECT 1 FROM private_home WHERE domain!=?1)",
                [&self.config.domain],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(conflict("this database belongs to a different Guild"));
        }
        if self
            .config
            .peers
            .iter()
            .any(|p| p.public_key == identity.public_key)
            || self
                .key
                .as_ref()
                .is_some_and(|k| k.public_key() == identity.public_key)
            || (self.config.data_dir.join("broker.key").try_exists()?
                && broker_key(&self.config.data_dir)
                    .map_err(|_| invalid("unable to verify broker credentials"))?
                    .public_key()
                    == identity.public_key)
        {
            return Err(conflict("this key is reserved for a broker"));
        }
        let member = Member {
            identity,
            account: Account::open(now),
            open_cases: 0,
        };
        if self
            .control_key
            .as_ref()
            .is_some_and(|key| key.public_key() == member.identity.public_key)
            || store::devices::reserved(db, &member.identity.public_key)?
            || store::is_like_a_member(db, &member.identity)?
        {
            return Err(conflict("this handle or public key is already registered"));
        }
        Ok(store::insert_member(db, &member)?)
    }

    /// What an operator should look at before closing the cases of a member.
    pub fn case_file(&self, member_id: &str) -> Result<CaseFile> {
        self.transact(|db| {
            let open_cases = require_member(db, member_id)?.open_cases;
            case_file(db, member_id, open_cases, vec![])
        })
    }

    /// Lift a suspension and close all cases of a member.
    pub fn reinstate_member(&self, member_id: &str) -> Result<()> {
        self.transact(|db| {
            let mut member = require_member(db, member_id)?;
            member.account.suspended = false;
            member.open_cases = 0;
            Ok(store::save_member(db, &member)?)
        })
    }

    pub fn members(&self, now: DateTime<Utc>) -> Result<Vec<MemberStatus>> {
        self.transact(|db| {
            store::members(db)?
                .iter()
                .map(|member| self.member_view(db, member, now))
                .collect()
        })
    }

    pub fn member_status(&self, member_id: &str, now: DateTime<Utc>) -> Result<MemberStatus> {
        self.transact(|db| self.member_view(db, &require_member(db, member_id)?, now))
    }

    /// Identity registered under `member_id`, for authenticating requests.
    pub fn identity(&self, member_id: &str) -> Result<Identity> {
        self.transact(|db| Ok(require_member(db, member_id)?.identity))
    }

    fn member_view(
        &self,
        db: &Connection,
        member: &Member,
        now: DateTime<Utc>,
    ) -> Result<MemberStatus> {
        let member_id = member.identity.canonical_id();
        Ok(MemberStatus {
            balance_ncu: self.ledger.balance(&member.account, now),
            reserved_ncu: store::reserved_ncu(db, &member_id)?,
            open_cases: member.open_cases,
            suspended: member.account.suspended,
            member_id,
        })
    }

    // ---- Jobs -------------------------------------------------------------

    /// Check everything about a submission that needs neither the dataset nor
    /// the requester's credit.
    pub fn review_job(&self, requester: &Identity, request: &SubmitJob) -> Result<JobManifest> {
        let SubmitJob {
            manifest,
            signature,
        } = request;
        let manifest = read_manifest(&self.config.domain, requester, manifest, signature)?;
        self.check_job(&manifest)?;
        Ok(manifest)
    }

    /// Remember a submission before anything is downloaded for it. Fails for a copy,
    /// which could otherwise be accepted after its requester was refused, or gave up.
    pub fn begin_submission(&self, request: &SignedRequest, now: DateTime<Utc>) -> Result<()> {
        self.once(
            request,
            now,
            |_| Ok(()),
            |_| {
                Err(conflict(
                    "a copy of this request came first; submit the job again to see what became of it",
                ))
            },
        )
    }

    /// Download the dataset of a workload and read what its verifier expects
    /// for each item. Empty if there is no verifier.
    pub async fn expected_answers(&self, workload: &WorkloadSpec) -> Result<Vec<f64>> {
        let Some(verifier) = workload.verifier.clone() else {
            return Ok(Vec::new());
        };
        let read = move |item: &_| {
            verifier
                .expected_answer(item)
                .map_err(|err| err.to_string())
        };
        let _turn = self.downloading.lock().await;
        let items = 0..workload.dataset_items;
        Ok(self.inputs.dataset_items(workload, items, read).await?)
    }

    /// Accept a job and lock its escrow. `answers` come from
    /// [`Broker::expected_answers`].
    pub fn submit_job(
        &self,
        requester: &Identity,
        request: &SubmitJob,
        answers: &[f64],
        now: DateTime<Utc>,
    ) -> Result<JobStatus> {
        let manifest = self.review_job(requester, request)?;
        if manifest.workload.verifier.is_some()
            && answers.len() != manifest.workload.dataset_items as usize
        {
            return Err(invalid("the verifier needs one answer per dataset item"));
        }

        let requester_id = requester.canonical_id();
        let job = Job {
            id: job_id(&self.config.domain, &requester_id, &request.manifest),
            requester_id,
            submitted_at: now,
            cancelled: false,
            closed_at: None,
            artifact_sha256: None,
            manifest,
        };
        self.transact(|db| {
            if !store::insert_job(db, &job, &request.manifest, &request.signature)? {
                return Err(conflict(format!("job '{}' was already submitted", job.id)));
            }
            store::insert_answers(db, &job.id, answers)?;
            let mut member = require_member(db, &job.requester_id)?;
            let reserved = store::reserved_ncu(db, &job.requester_id)?;
            let escrow = self.ledger.lock_escrow(
                &mut member.account,
                reserved,
                EscrowTerms {
                    job_id: &job.id,
                    requester_id: &job.requester_id,
                    collateral_ncu: job.manifest.estimated_ncu()
                        * self.config.policy.escrow_multiplier,
                    publish_target_uri: &job.manifest.artifact.publish_target,
                    license: &job.manifest.metadata.license,
                    publication_window_hours: job.manifest.artifact.publication_deadline_hours,
                },
                now,
            )?;
            store::save_member(db, &member)?;
            let claim = None;
            store::save_escrow(db, &EscrowRow { escrow, claim })?;
            job_view(db, &job)
        })
    }

    /// Guild policy, on top of the invariants every manifest must satisfy.
    fn check_job(&self, manifest: &JobManifest) -> Result<()> {
        let policy = &self.config.policy;
        for runtime in &manifest.workload.runtimes {
            if !self.config.approved_runtimes.contains(runtime) {
                return Err(invalid(format!(
                    "runtime '{runtime}' is not approved by this Guild"
                )));
            }
        }
        check_price(policy, manifest)?;
        if manifest.shard_count() > policy.max_shards_per_job {
            return Err(invalid(format!(
                "the job has {} shards; this Guild allows {}",
                manifest.shard_count(),
                policy.max_shards_per_job
            )));
        }
        Ok(())
    }

    pub fn jobs(&self) -> Result<Vec<JobStatus>> {
        self.transact(|db| {
            store::jobs(db)?
                .iter()
                .map(|job| job_view(db, job))
                .collect()
        })
    }

    pub fn job_status(&self, job_id: &str) -> Result<JobStatus> {
        self.transact(|db| job_view(db, &require_job(db, job_id)?))
    }

    pub(crate) fn peer_job_status(&self, job_id: &str) -> Result<PeerJobStatus> {
        let (job, reported_at, parts) = self.transact(|db| {
            let job = require_job(db, job_id)?;
            if !job.manifest.scheduling.peers {
                return Err(BrokerError::NotFound("job"));
            }
            let row = store::escrow(db, job_id)?;
            let reported_at = row.claim.as_ref().map(|c| c.reported_at);
            let parts = job
                .closed_at
                .map(|_| store::verified_shards(db, job_id))
                .transpose()?;
            Ok((view_with_escrow(db, &job, row)?, reported_at, parts))
        })?;
        // A closed job keeps these files. Do not hold the database while counting bytes.
        let verified_outputs = parts
            .map(|parts| {
                parts
                    .into_iter()
                    .map(|(shard_index, sha256)| {
                        let size = self.outputs.path(&sha256).metadata()?.len();
                        Ok(VerifiedOutput {
                            shard_index,
                            sha256,
                            size,
                        })
                    })
                    .collect::<io::Result<_>>()
            })
            .transpose()?;
        Ok(PeerJobStatus {
            job,
            verified_outputs,
            reported_at,
        })
    }

    /// Jobs that other Guilds may work on, unless they are over.
    ///
    /// The first job of each requester comes before the second of anyone, so that nobody
    /// can hide the jobs of others behind thousands of cheap ones.
    pub fn shared_jobs(&self) -> Result<Vec<JobStatus>> {
        self.transact(|db| {
            let mut jobs = store::leasable_jobs(db)?;
            jobs.retain(Job::is_shared);
            jobs.sort_by(|a, b| (a.submitted_at, &a.id).cmp(&(b.submitted_at, &b.id)));
            let mut earlier = HashMap::new();
            let mut turns: Vec<_> = jobs
                .iter()
                .map(|job| {
                    let count = earlier.entry(&job.requester_id).or_insert(0_usize);
                    *count += 1;
                    (*count, job)
                })
                .collect();
            turns.sort_by_key(|(turn, _)| *turn);
            let first = turns.iter().take(MAX_SHARED_JOBS);
            first.map(|(_, job)| job_view(db, job)).collect()
        })
    }

    /// Fail unless other Guilds may know about a job. They cannot tell whether one that
    /// stays at home exists.
    pub fn require_shared(&self, job_id: &str) -> Result<()> {
        let job = self.transact(|db| require_job(db, job_id))?;
        if job.manifest.scheduling.peers {
            Ok(())
        } else {
            Err(BrokerError::NotFound("job"))
        }
    }

    /// What proves to others who asked for a job.
    pub fn signed_manifest(&self, job_id: &str) -> Result<SignedManifest> {
        self.transact(|db| {
            let job = require_job(db, job_id)?;
            let (manifest, signature) = store::signed_manifest(db, job_id)?;
            Ok(SignedManifest {
                manifest,
                signature,
                requester: require_member(db, &job.requester_id)?.identity,
            })
        })
    }

    /// Stop starting new work for a job. Running shards finish and are paid.
    pub fn cancel_job(
        &self,
        requester_id: &str,
        job_id: &str,
        request: &SignedRequest,
        now: DateTime<Utc>,
    ) -> Result<JobStatus> {
        let work = |db: &Connection| {
            if require_own_job(db, requester_id, job_id)?
                .closed_at
                .is_some()
            {
                return Err(conflict("the job is already closed"));
            }
            store::mark_cancelled(db, job_id)?;
            store::drop_idle_shards(db, job_id)?;
            for at in store::shards_under_audit(db, job_id)? {
                let results = store::submitted_leases(db, &at)?;
                if !outlasts_job(&submissions(db, &results)?) {
                    store::end_window(db, &at, now)?;
                }
            }
            self.sweep(db, now)?;
            self.close_job(db, job_id, now)?;
            job_view(db, &require_job(db, job_id)?)
        };
        self.once(request, now, work, |db| {
            job_view(db, &require_own_job(db, requester_id, job_id)?)
        })
    }

    /// Files that make up a closed job's artifact, in order.
    pub fn artifact_files(&self, job_id: &str) -> Result<Vec<PathBuf>> {
        self.transact(|db| {
            if require_job(db, job_id)?.artifact_sha256.is_none() {
                return Err(conflict("the job has no artifact yet"));
            }
            let digests = store::verified_outputs(db, job_id)?;
            Ok(digests
                .iter()
                .map(|digest| self.outputs.path(digest))
                .collect())
        })
    }

    // ---- Publication ------------------------------------------------------

    /// Record that the requester published the artifact.
    pub fn claim_publication(
        &self,
        requester_id: &str,
        job_id: &str,
        request: &SignedRequest,
        report: &PublicationClaim,
        now: DateTime<Utc>,
    ) -> Result<JobStatus> {
        let work = |db: &Connection| {
            let job = require_own_job(db, requester_id, job_id)?;
            let target = PublishTarget::parse(&job.manifest.artifact.publish_target);
            if target.is_some_and(|target| !target.accepts_revision(&report.revision)) {
                return Err(invalid(
                    "revision must be a full commit hash, since branches and tags can move",
                ));
            }
            if !is_file_path(&report.path) {
                return Err(invalid(
                    "path must name a file in the repository, using only ASCII letters, digits, \
                     '.', '_', and '-'",
                ));
            }
            let mut row = store::escrow(db, job_id)?;
            if row.escrow.status != EscrowStatus::Locked {
                return Err(LedgerError::EscrowAlreadyFinalized(job_id.to_string()).into());
            }
            let Some(artifact) = &job.artifact_sha256 else {
                return Err(conflict("the job has no artifact yet"));
            };
            if *artifact != report.sha256 {
                return Err(conflict(format!(
                    "published digest {} differs from the job's artifact {artifact}",
                    report.sha256
                )));
            }
            if row.escrow.deadline.is_some_and(|deadline| now > deadline) {
                return Err(LedgerError::PublicationTooLate(job_id.to_string()).into());
            }
            row.claim = Some(ClaimRow {
                report: report.clone(),
                reported_at: now,
                problem: None,
                next_check_at: Some(now),
            });
            store::save_escrow(db, &row)?;
            job_view(db, &job)
        };
        // A copy must not replace the correction of a report.
        let copy = |db: &Connection| {
            let job = require_own_job(db, requester_id, job_id)?;
            match store::escrow(db, job_id)?.claim {
                Some(claim) if claim.report == *report => job_view(db, &job),
                _ => Err(conflict(
                    "a copy of this request came first, and the report does not count now",
                )),
            }
        };
        let status = self.once(request, now, work, copy)?;
        self.reported.notify_one();
        Ok(status)
    }

    /// Reported publications that nobody has decided yet.
    pub fn claimed_publications(&self) -> Result<Vec<JobStatus>> {
        self.transact(|db| {
            store::claimed_escrows(db)?
                .iter()
                .map(|row| job_view(db, &require_job(db, &row.escrow.job_id)?))
                .collect()
        })
    }

    /// Completes when a publication was reported since the last call.
    pub async fn publication_reported(&self) {
        self.reported.notified().await;
    }

    /// Reports that have to be looked at now.
    pub fn due_checks(&self, now: DateTime<Utc>) -> Result<Vec<DueCheck>> {
        self.transact(|db| {
            let mut due = Vec::new();
            for EscrowRow { escrow, claim } in store::escrows_to_check(db, now)? {
                let target = PublishTarget::parse(&escrow.publish_target_uri);
                let (Some(target), Some(claim)) = (target, claim) else {
                    continue; // From before targets were checked.
                };
                let mut size = 0;
                for digest in store::verified_outputs(db, &escrow.job_id)? {
                    size += std::fs::metadata(self.outputs.path(&digest))?.len();
                }
                let PublicationClaim {
                    revision,
                    path,
                    sha256,
                } = claim.report.clone();
                due.push(DueCheck {
                    job_id: escrow.job_id,
                    claim,
                    publication: Publication {
                        target,
                        license: escrow.license,
                        revision,
                        path,
                        sha256,
                        size,
                    },
                });
            }
            Ok(due)
        })
    }

    /// Look at the publish target. Downloads the artifact, so this can take a
    /// while.
    pub async fn check_publication(&self, due: &DueCheck) -> Finding {
        self.publications.check(&due.publication).await
    }

    /// Act on what a check found. Returns `None` if the finding is outdated
    /// because the report was replaced or decided in the meantime.
    pub fn record_finding(
        &self,
        due: &DueCheck,
        finding: Finding,
        now: DateTime<Utc>,
    ) -> Result<Option<JobStatus>> {
        self.transact(|db| {
            let mut row = store::escrow(db, &due.job_id)?;
            if row.escrow.status != EscrowStatus::Locked || row.claim.as_ref() != Some(&due.claim) {
                return Ok(None);
            }
            let reported_at = due.claim.reported_at;
            let mut claim = due.claim.clone();
            match judge_report(finding, reported_at, row.escrow.deadline, now) {
                ReportVerdict::Settle => {
                    let job = require_job(db, &due.job_id)?;
                    return self.settle(db, &job, row, now).map(Some);
                }
                ReportVerdict::Forfeit { problem } => {
                    let mut requester = require_member(db, &row.escrow.requester_id)?;
                    self.ledger
                        .forfeit_escrow(&mut requester.account, &mut row.escrow, now)?;
                    store::save_member(db, &requester)?;
                    claim.problem = Some(problem);
                }
                ReportVerdict::CheckAgain { at, problem } => {
                    claim.problem = Some(problem);
                    claim.next_check_at = Some(at);
                }
            }
            row.claim = Some(claim);
            store::save_escrow(db, &row)?;
            job_view(db, &require_job(db, &due.job_id)?).map(Some)
        })
    }

    /// Confirm that an artifact is public under its declared license, which
    /// returns the collateral.
    pub fn confirm_publication(&self, job_id: &str, now: DateTime<Utc>) -> Result<JobStatus> {
        self.transact(|db| {
            let job = require_job(db, job_id)?;
            self.settle(db, &job, store::escrow(db, job_id)?, now)
        })
    }

    fn settle(
        &self,
        db: &Connection,
        job: &Job,
        mut row: EscrowRow,
        now: DateTime<Utc>,
    ) -> Result<JobStatus> {
        let Some(claim) = &mut row.claim else {
            return Err(conflict("the requester has not reported a publication"));
        };
        claim.problem = None;
        let mut member = require_member(db, &job.requester_id)?;
        self.ledger.settle_escrow(
            &mut member.account,
            &mut row.escrow,
            &claim.report.sha256,
            claim.reported_at,
            now,
        )?;
        store::save_member(db, &member)?;
        store::save_escrow(db, &row)?;
        job_view(db, job)
    }

    /// Dismiss a publication report. The requester may report again until the
    /// deadline; after it, the collateral is forfeited.
    pub fn reject_publication(&self, job_id: &str) -> Result<JobStatus> {
        self.transact(|db| {
            let job = require_job(db, job_id)?;
            let mut row = store::escrow(db, job_id)?;
            if row.escrow.status != EscrowStatus::Locked || row.claim.is_none() {
                return Err(conflict("there is no pending publication to reject"));
            }
            row.claim = None;
            store::save_escrow(db, &row)?;
            job_view(db, &job)
        })
    }

    // ---- Leases -----------------------------------------------------------

    /// Lease the most urgent shard this worker can run, if there is one.
    ///
    /// A copy of a request gets the same lease. Refusing it would not do, because the
    /// copy can be the first to arrive, and then the worker has to learn of its lease.
    pub fn request_lease(
        &self,
        worker_id: &str,
        request: &SignedRequest,
        offer: &LeaseRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<Lease>> {
        self.grant_once(request, now, |db| {
            self.local_lease(db, worker_id, offer, now)
        })
    }

    fn local_lease(
        &self,
        db: &Connection,
        worker_id: &str,
        offer: &LeaseRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<Lease>> {
        let lease = self.find_local_lease(db, worker_id, offer, now)?;
        store::save_offer(db, worker_id, &self.essence(offer), now - AWAKE_FOR, now)?;
        Ok(lease)
    }

    /// The second look after a peer visit is still part of the original poll.
    fn find_local_lease(
        &self,
        db: &Connection,
        worker_id: &str,
        offer: &LeaseRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<Lease>> {
        store::borrowed::expire(db, now)?;
        let worker = require_member(db, worker_id)?;
        if worker.standing() == Standing::Stopped {
            return Err(conflict(
                "too many of your results were wrong; ask a Guild operator to look at them",
            ));
        }
        if store::active_leases_of(db, worker_id)? >= self.config.policy.max_leases_per_worker {
            return Err(conflict("too many active leases"));
        }
        let applicant = Applicant {
            worker: &worker.identity,
            holder: worker_id,
            is_trusted: worker.standing() == Standing::Trusted,
            let_down: HashSet::new(),
            peer: None,
        };
        self.find_lease(db, &applicant, offer, now)
    }

    /// Lease a shard to the peer that signed the request, for one of its workers.
    pub fn request_lease_for_peer(
        &self,
        domain: &str,
        request: &SignedRequest,
        ask: &PeerLeaseRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<Lease>> {
        self.grant_once(request, now, |db| {
            let peer = self.config.peer(domain);
            let peer = peer.ok_or(BrokerError::NotFound("peer"))?;
            if peer.closing {
                return Err(conflict("this peering is closing"));
            }
            if ask.rules != hearth_core::RESULT_RULES {
                return Err(invalid(format!(
                    "this Guild uses version {} of the result rules",
                    hearth_core::RESULT_RULES
                )));
            }
            if ask.jobs.len() > MAX_SHARED_JOBS {
                return Err(invalid(format!("ask for at most {MAX_SHARED_JOBS} jobs")));
            }
            if !ask.max_quoted_ncu.is_finite() {
                return Err(invalid("max_quoted_ncu must be finite"));
            }
            let worker = Identity::new(&ask.worker.handle, domain, &ask.worker.public_key);
            check_identity(domain, &worker)?;
            if self
                .key
                .as_ref()
                .is_some_and(|key| key.public_key() == worker.public_key)
                || self
                    .config
                    .peers
                    .iter()
                    .any(|peer| peer.public_key == worker.public_key)
                || store::devices::reserved(db, &worker.public_key)?
            {
                return Err(conflict("this key is reserved for a broker"));
            }
            if store::is_like_a_member(db, &worker)? {
                return Err(conflict(
                    "this handle or public key belongs to a member of this Guild, who has to \
                     work under their own name",
                ));
            }
            let standing = store::peer_record(db, domain)?.standing();
            if standing == Standing::Stopped {
                return Err(conflict(
                    "too many results from your Guild were wrong; our operator has to look at them",
                ));
            }
            if store::has_peer_case(db, &worker)? {
                return Err(conflict(
                    "a result of this worker was wrong; our operator has to look at it",
                ));
            }
            if store::open_leases_of(db, domain)? >= peer.max_open_shards {
                return Err(conflict("too many open shards"));
            }
            let offers = store::offers(db, now - AWAKE_FOR, now)?;
            let most = self.config.policy.failures_per_worker();
            let let_down = store::let_down(db, domain, most, now - NO_SCORES_FOR, now)?;
            let applicant = Applicant {
                worker: &worker,
                holder: domain,
                is_trusted: standing == Standing::Trusted,
                let_down,
                peer: Some((ask, &offers)),
            };
            let Some(offer) = peer_offer(peer, &ask.offer) else {
                return Ok(None);
            };
            self.find_lease(db, &applicant, &offer, now)
        })
    }

    /// Look for a lease, unless this is a copy of a request that got an answer.
    fn grant_once(
        &self,
        request: &SignedRequest,
        now: DateTime<Utc>,
        find: impl FnOnce(&Connection) -> Result<Option<Lease>>,
    ) -> Result<Option<Lease>> {
        let sha256 = &request.sha256;
        self.once(
            request,
            now,
            |db| {
                self.sweep(db, now)?;
                let lease = find(db)?;
                store::set_answer(db, sha256, lease.as_ref())?;
                Ok(lease)
            },
            |db| {
                store::answer(db, sha256)?
                    .ok_or_else(|| conflict("a copy of this request came first and was refused"))
            },
        )
    }

    fn find_lease(
        &self,
        db: &Connection,
        applicant: &Applicant<'_>,
        offer: &LeaseRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<Lease>> {
        let jobs = match applicant.peer {
            Some((ask, _)) => store::requested_jobs(db, &ask.jobs)?,
            None => store::leasable_jobs(db)?,
        };
        for job in self.jobs_by_priority(db, jobs, now)? {
            if let Some(lease) = self.try_lease(db, &job, applicant, offer, now)? {
                return Ok(Some(lease));
            }
        }
        Ok(None)
    }

    /// An offer in terms of what this Guild knows. The rest could fill the database.
    fn essence(&self, offer: &LeaseRequest) -> LeaseRequest {
        let mut runtimes = self.config.approved_runtimes.clone();
        runtimes.retain(|runtime| offer.runtimes.contains(runtime));
        let mut primitives = WorkloadPrimitive::all().to_vec();
        primitives.retain(|primitive| accepts(offer, *primitive));
        LeaseRequest {
            runtimes,
            vram_gb: offer.vram_gb,
            primitives,
        }
    }

    /// What an offer could run a job with, in the worker's order of preference. The Guild
    /// may have dropped a runtime since the job was submitted.
    fn runtimes_for<'a>(&self, job: &Job, offer: &'a LeaseRequest) -> Vec<&'a str> {
        let (workload, scheduling) = (&job.manifest.workload, &job.manifest.scheduling);
        if scheduling.min_vram_gb > offer.vram_gb || !accepts(offer, workload.primitive) {
            return vec![];
        }
        let approved = &self.config.approved_runtimes;
        let runtimes = offer.runtimes.iter();
        runtimes
            .filter(|runtime| workload.runtimes.contains(runtime) && approved.contains(runtime))
            .map(String::as_str)
            .collect()
    }

    /// The members who could score the shards of a job.
    fn judges_of<'a>(config: &GuildConfig, job: &Job, offers: &'a Offers) -> Vec<&'a str> {
        let (workload, scheduling) = (&job.manifest.workload, &job.manifest.scheduling);
        let approved = &config.approved_runtimes;
        let mut judges: Vec<&str> = workload
            .runtimes
            .iter()
            .filter(|runtime| approved.contains(runtime))
            .filter_map(|runtime| offers.get(runtime)?.get(workload.primitive.as_str()))
            .flatten()
            .filter(|(member, vram_gb)| {
                *vram_gb >= scheduling.min_vram_gb && *member != job.requester_id
            })
            .map(|(member, _)| member.as_str())
            .collect();
        judges.sort_unstable();
        judges.dedup();
        judges
    }

    fn jobs_by_priority(
        &self,
        db: &Connection,
        jobs: Vec<Job>,
        now: DateTime<Utc>,
    ) -> Result<Vec<Job>> {
        let mut balances = HashMap::new();
        let mut ranked = Vec::new();
        for job in jobs {
            let balance = match balances.get(&job.requester_id) {
                Some(&balance) => balance,
                None => {
                    let requester = require_member(db, &job.requester_id)?;
                    let balance = self.ledger.balance(&requester.account, now);
                    balances.insert(job.requester_id.clone(), balance);
                    balance
                }
            };
            let waited_hours = (now - job.submitted_at).num_seconds().max(0) as f64 / 3_600.0;
            let score = balance + waited_hours * self.config.policy.aging_ncu_per_hour;
            ranked.push((score, job));
        }
        ranked.sort_by(|(a_score, a), (b_score, b)| {
            b_score
                .total_cmp(a_score)
                .then_with(|| (a.submitted_at, &a.id).cmp(&(b.submitted_at, &b.id)))
        });
        Ok(ranked.into_iter().map(|(_, job)| job).collect())
    }

    fn try_lease(
        &self,
        db: &Connection,
        job: &Job,
        applicant: &Applicant<'_>,
        offer: &LeaseRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<Lease>> {
        let (workload, scheduling) = (&job.manifest.workload, &job.manifest.scheduling);
        let runtimes = self.runtimes_for(job, offer);
        let Some(&preferred) = runtimes.first() else {
            return Ok(None);
        };
        let is_peer = applicant.peer.is_some();
        if is_peer && !job.is_shared() {
            return Ok(None);
        }

        let (worker, holder) = (applicant.worker, applicant.holder);
        let candidate = Candidate {
            holder,
            member: (!is_peer).then_some(worker),
            is_trusted: applicant.is_trusted,
            may_score: !applicant.let_down.contains(&job.requester_id),
            judges: applicant
                .peer
                .map(|(_, offers)| Self::judges_of(&self.config, job, offers)),
        };
        let since = now - COOL_DOWN;
        let Some(shard) = store::next_shard(db, job, &candidate, &runtimes, since)? else {
            return Ok(None);
        };
        let output_to_score = match scheduling.audit {
            AuditMethod::Likelihood if shard.phase != Phase::Primary => {
                let primary = store::submitted_leases(db, &shard.at)?.swap_remove(0);
                primary.output_sha256
            }
            _ => None,
        };
        let completions_to_score = match &output_to_score {
            Some(_) => completions_to_score(job, &shard),
            None => vec![],
        };
        // Scores come first, so there are none left if this is not one. A rerun
        // must not be an exception: its worker would know that it is an audit.
        if output_to_score.is_none() && self.is_kept_away(db, job, holder, now)? {
            return Ok(None);
        }
        let quote = if output_to_score.is_some() {
            job.manifest
                .scoring_price(completions_to_score.len() as u32)
        } else {
            scheduling.ncu_per_shard
        };
        // A peer may be able to afford a score but not the whole shard.
        if applicant
            .peer
            .is_some_and(|(ask, _)| quote > ask.max_quoted_ncu)
        {
            return Ok(None);
        }

        // The first lease of a shard also reserves what an audit costs, which then needs no
        // credit. Otherwise nobody could look at results once their requester has none
        // left. One audit may go beyond the limit, so that whoever has not earned anything
        // yet can still pay for an expensive shard. But most results of a peer are audited.
        let mut reserved_ncu = 0.0;
        if shard.phase == Phase::Primary {
            reserved_ncu = quote + job.manifest.audit_ncu(shard.at.index);
            let requester = require_member(db, &job.requester_id)?;
            let reserved = store::reserved_ncu(db, &job.requester_id)?;
            let needed = if is_peer { reserved_ncu } else { quote };
            match self
                .ledger
                .check_funds(&requester.account, reserved, needed, now)
            {
                Ok(()) => {}
                // The job waits until its requester has earned more credit.
                Err(LedgerError::OverdraftExceeded { .. }) => return Ok(None),
                Err(err) => return Err(err.into()),
            }
        }

        let policy = &self.config.policy;
        let row = LeaseRow {
            id: crate::random_id()?,
            worker_id: worker.canonical_id(),
            holder: holder.to_string(),
            worker_key: is_peer.then(|| worker.public_key.clone()),
            max_output_bytes: Some(policy.max_output_bytes as u32),
            runtime: shard
                .required_runtime
                .unwrap_or_else(|| preferred.to_string()),
            quoted_ncu: quote,
            reserved_ncu,
            granted_at: now,
            // Promise the same end that the database can keep.
            expires_at: now.trunc_subsecs(3) + Duration::seconds(policy.lease_secs.into()),
            state: LeaseState::Active,
            scoring: output_to_score.is_some(),
            output_sha256: output_to_score.clone(),
            receipt: None,
            set_aside: false,
            at: shard.at,
        };
        store::insert_lease(db, &row)?;
        let items = job.manifest.shard_items(row.at.index);
        Ok(Some(Lease {
            lease_id: row.id,
            job_id: row.at.job_id,
            shard_index: row.at.index,
            items_start: items.start,
            items_end: items.end,
            runtime: row.runtime,
            workload: workload.clone(),
            output_to_score,
            completions_to_score,
            max_output_bytes: policy.max_output_bytes,
            quoted_ncu: row.quoted_ncu,
            expires_at: row.expires_at,
        }))
    }

    /// Whether a member or a peer gave up so much of a job that others should run it.
    fn is_kept_away(
        &self,
        db: &Connection,
        job: &Job,
        holder: &str,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let unfinished = store::unfinished_executions(db, &job.id, holder, now - COOL_DOWN)?;
        Ok(
            unfinished >= i64::from(self.config.policy.failures_per_worker())
                && store::others_in_guild(db, job, holder, now - ALONE_AFTER)?,
        )
    }

    /// Extend a running lease and return its new expiry.
    pub fn renew_lease(
        &self,
        holder: &str,
        lease_id: &str,
        request: &SignedRequest,
        now: DateTime<Utc>,
    ) -> Result<DateTime<Utc>> {
        let work = |db: &Connection| {
            let lease = require_active_lease(db, holder, lease_id, now)?;
            let policy = &self.config.policy;
            let limit = lease.granted_at + Duration::seconds(policy.max_lease_secs.into());
            // A new policy or an earlier request arriving last must not take time away.
            let expires_at = (now.trunc_subsecs(3) + Duration::seconds(policy.lease_secs.into()))
                .min(limit)
                .max(lease.expires_at);
            store::set_lease_end(db, lease_id, expires_at)?;
            Ok(expires_at)
        };
        self.once(request, now, work, |db| {
            Ok(require_active_lease(db, holder, lease_id, now)?.expires_at)
        })
    }

    /// Give up a lease so that someone else can run the shard.
    pub fn release_lease(
        &self,
        holder: &str,
        lease_id: &str,
        request: &SignedRequest,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let work = |db: &Connection| {
            if let Some(held) = store::relay::held(db, holder, lease_id, now)? {
                store::relay::enqueue(db, &held.peer, lease_id, now)?;
                return Ok(Some(held.peer));
            }
            let lease = require_active_lease(db, holder, lease_id, now)?;
            store::set_lease_state(db, lease_id, LeaseState::Released)?;
            store::set_lease_end(db, lease_id, now)?;
            self.record_failed_attempt(db, &lease, now)?;
            Ok(None)
        };
        let peer = self.once(request, now, work, |_| {
            Err(conflict("a copy of this request came first"))
        })?;
        if let Some(peer) = peer {
            self.wake_sender(&peer);
        }
        Ok(())
    }

    /// The file with the output that the holder of a running lease has to score.
    pub fn output_to_score(
        &self,
        holder: &str,
        lease_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(PathBuf, [u8; 32])> {
        let output = self.transact(|db| {
            if let Some(copy) = store::relay::held(db, holder, lease_id, now)? {
                return Ok(copy.output.filter(|_| copy.lease.output_to_score.is_some()));
            }
            let lease = require_active_lease(db, holder, lease_id, now)?;
            Ok(lease.output_sha256.filter(|_| lease.scoring))
        })?;
        match output {
            Some(digest) => {
                let mut sha256 = [0; 32];
                hex::decode_to_slice(&digest, &mut sha256).map_err(io::Error::other)?;
                Ok((self.outputs.path(&digest), sha256))
            }
            _ => Err(conflict("this lease is not for scoring an output")),
        }
    }

    /// A lease can outlive a change of policy. The signature is not yet
    /// checked, so read no other part of the lease here.
    pub(crate) fn output_limit(&self, holder: &str, lease_id: &str) -> Result<usize> {
        let db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(store::output_limit(&db, holder, lease_id)?
            .map_or(self.config.policy.max_output_bytes, |n| n as usize))
    }

    /// Store the output of a running lease and return its digest.
    pub fn store_output(
        &self,
        holder: &str,
        lease_id: &str,
        bytes: &[u8],
        now: DateTime<Utc>,
    ) -> Result<String> {
        let digest = hearth_client::auth::sha256_hex(bytes);
        // Before there is a file, because nothing else keeps it from being deleted.
        self.transact(|db| {
            let (limit, known) = if let Some(copy) = store::relay::held(db, holder, lease_id, now)?
            {
                if copy.lease.output_to_score.is_some() {
                    return Err(conflict("a scorer cannot upload a text"));
                }
                (copy.lease.max_output_bytes, copy.output)
            } else {
                let lease = require_active_lease(db, holder, lease_id, now)?;
                let limit = lease
                    .max_output_bytes
                    .map_or(self.config.policy.max_output_bytes, |n| n as usize);
                (limit, lease.output_sha256)
            };
            if bytes.len() > limit {
                return Err(invalid("the output exceeds this Guild's size limit"));
            }
            // One output per lease, so a worker cannot fill the disk.
            if known.is_some_and(|other| other != digest) {
                return Err(conflict("this lease already has a different output"));
            }
            Ok(store::set_lease_output(db, lease_id, &digest)?)
        })?;
        self.save_output(lease_id, digest, bytes)
    }

    fn save_output(&self, lease_id: &str, digest: String, bytes: &[u8]) -> Result<String> {
        if let Some(upload) = self.outputs.prepare(&digest, bytes, Some(lease_id))? {
            // The lease may have ended and cleanup may have forgotten the
            // output during the write. Check and rename under the same lock.
            self.transact(|db| {
                if !store::knows_output(db, lease_id, &digest)? {
                    return Err(conflict("this lease no longer needs the output"));
                }
                Ok(upload.publish()?)
            })?;
        }
        Ok(digest)
    }

    /// Accept a signed result and advance its shard.
    ///
    /// Sending the same receipt again succeeds without effect, so a worker can
    /// retry after a lost response.
    pub fn submit_receipt(
        &self,
        holder: &str,
        lease_id: &str,
        receipt: &ShardReceipt,
        now: DateTime<Utc>,
    ) -> Result<()> {
        if let Some(peer) = self.transact(|db| Ok(store::relay::owner(db, holder, lease_id)?))? {
            self.accept_delivery(&peer, holder, lease_id, receipt, now)?;
            self.wake_sender(&peer);
            return Ok(());
        }
        let checked = self.check_output(holder, lease_id, now)?;
        self.transact(|db| {
            let known = store::lease(db, lease_id)?;
            if known.is_some_and(|lease| {
                lease.holder == holder && lease.receipt.as_ref() == Some(receipt)
            }) {
                return Ok(());
            }
            let lease = require_active_lease(db, holder, lease_id, now)?;
            let job = require_job(db, &lease.at.job_id)?;
            let shard = store::shard(db, &lease.at)?;
            check_receipt(&worker_of(db, &lease)?, &job, &lease, &shard, receipt)?;
            let by_likelihood = job.manifest.scheduling.audit == AuditMethod::Likelihood;
            let has_verifier = job.manifest.workload.verifier.is_some();
            let checked = match checked {
                Some(checked) => checked,
                None if by_likelihood || has_verifier => {
                    return Err(conflict(
                        "the output came after the receipt; send that again",
                    ));
                }
                None => {
                    // A rerun needs no labels, but it still needs a file. Check here:
                    // an upload could have reserved the name since check_output ran.
                    if !self.outputs.path(&receipt.output_sha256).try_exists()? {
                        return Err(conflict(NO_OUTPUT));
                    }
                    CheckedOutput::default()
                }
            };
            if has_verifier && checked.metrics != receipt.metrics {
                return Err(invalid("the receipt's metrics do not match the output"));
            }
            store::store_receipt(db, lease_id, receipt)?;
            store::set_lease_end(db, lease_id, now)?;

            let results = store::submitted_leases(db, &lease.at)?;
            // Sampling happens after the primary result is fixed, so its
            // worker cannot know whether it will be checked.
            let audited = results.len() > 1 || self.is_audited(db, &job, &lease)?;
            // Inventing a result takes no time, but it takes others a while to find
            // out. So results count in the order in which they were handed in.
            let waits = !audited && store::awaits_verdict(db, holder)?;
            if by_likelihood && results.len() == 1 && (audited || waits) {
                // Nor can its worker know which parts of it others will look at.
                let places = draw_sample(&checked.most_tokens, || (self.dice)())?;
                store::set_completions_to_score(db, &lease.at, &places)?;
            }
            if waits {
                return Ok(());
            }
            let window = if audited {
                AuditWindow::Open
            } else {
                AuditWindow::Skipped
            };
            let progress = self.advance_shard(db, &job, &lease.at, &results, window, now)?;
            if progress == Progress::Open {
                return Ok(());
            }
            self.close_job(db, &job.id, now)?;
            let mut decided = Decided::default();
            decided.add(&results, progress);
            self.resume_waiting(db, &decided, now)
        })
    }

    /// Whether there is a reason to look at a text.
    fn is_audited(&self, db: &Connection, job: &Job, text: &LeaseRow) -> Result<bool> {
        let rate = job.manifest.scheduling.spot_check_rate;
        if text.is_from_peer() {
            let record = store::peer_record(db, &text.holder)?;
            return Ok((self.dice)()? < record.audit_rate(text.quoted_ncu, rate));
        }
        let doubted = require_member(db, &text.holder)?.standing() != Standing::Trusted;
        Ok(doubted || (!job.cancelled && (self.dice)()? < rate))
    }

    /// Check the shape and the labels in the output of a running lease.
    /// `None` means that this job does not need that, or that there is no output.
    ///
    /// Reading an output can take a while, so this is a transaction of its own.
    /// It cannot go stale: a lease keeps its first output.
    fn check_output(
        &self,
        holder: &str,
        lease_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<CheckedOutput>> {
        let found = self.transact(|db| {
            let Some(lease) = store::lease(db, lease_id)?
                .filter(|lease| lease.holder == holder && lease.state == LeaseState::Active)
            else {
                return Ok(None);
            };
            // Before refusing a late receipt, make expiry final. An earlier
            // copy may still be reading the output with time left on its clock.
            if lease.expires_at <= now {
                self.lapse(db, &lease, now)?;
                return Ok(None);
            }
            let Job { id, manifest, .. } = require_job(db, &lease.at.job_id)?;
            let items = manifest.shard_items(lease.at.index);
            let answers = store::answers(db, &id, &items)?;
            Ok(lease
                .output_sha256
                .map(|output| (output, manifest, items, answers)))
        })?;
        let Some((output, manifest, items, answers)) = found else {
            return Ok(None);
        };
        let workload = manifest.workload;
        if workload.verifier.is_none() && manifest.scheduling.audit == AuditMethod::Rerun {
            return Ok(None);
        }
        let path = self.outputs.path(&output);
        // It may still be on its way, or the disk was full.
        if !path.try_exists()? {
            return Err(conflict(NO_OUTPUT));
        }
        let bytes = std::fs::read(path)?;
        check_text(&workload, items, &answers, &bytes).map(Some)
    }

    /// Judge the results of a shard.
    fn advance_shard(
        &self,
        db: &Connection,
        job: &Job,
        at: &ShardRef,
        results: &[LeaseRow],
        window: AuditWindow,
        now: DateTime<Utc>,
    ) -> Result<Progress> {
        let verifier = ShardVerifier::for_manifest(&job.manifest);
        let mut submissions = submissions(db, results)?;
        let mut window = window;
        let verdict = loop {
            match verifier.adjudicate(&submissions, window) {
                Verdict::SetAside(index) => {
                    store::set_aside(db, &results[index].id)?;
                    submissions[index].set_aside = true;
                    window = AuditWindow::Open;
                }
                verdict => break verdict,
            }
        };
        let window_ends_at = if job.cancelled && !outlasts_job(&submissions) {
            now
        } else {
            now + Duration::hours(self.config.policy.audit_window_hours.into())
        };
        let required_runtime = verifier
            .requires_same_runtime()
            .then_some(results[0].runtime.as_str());
        let next = verifier.next_scorers(&submissions);
        match verdict {
            Verdict::NeedsAudit => {
                let phase = Phase::Audit;
                store::await_opinion(db, at, phase, next, required_runtime, window_ends_at)?;
                return Ok(Progress::Open);
            }
            Verdict::NeedsTieBreak => {
                let phase = Phase::TieBreak;
                store::await_opinion(db, at, phase, next, required_runtime, window_ends_at)?;
                return Ok(Progress::Open);
            }
            Verdict::StartOver {
                contradicted: false,
            } => {
                self.start_over(db, results, "nobody whose score counts came in time", now)?;
            }
            Verdict::StartOver { contradicted: true } => {
                let text = &results[0];
                store::mark_contradicted(db, &text.id)?;
                self.start_over(db, results, "members did not agree about the text", now)?;
                tracing::warn!(
                    worker = text.worker_id,
                    job = at.job_id,
                    shard = at.index,
                    "members do not agree about this text of a peer; an operator should look at it"
                );
                return Ok(Progress::Contradicted);
            }
            Verdict::Verified {
                agreeing,
                outvoted,
                audited,
            } => {
                self.settle_leases(db, job, results, &agreeing, &outvoted, now)?;
                let output = &submissions[agreeing[0]].receipt.output_sha256;
                store::verify_shard(db, at, output, audited)?;
                let text = &results[0];
                if let Some(writer) = text.foreign_worker() {
                    if audited {
                        let mut record = store::peer_record(db, &text.holder)?;
                        record.text_passed(text.quoted_ncu);
                        store::save_peer_record(db, &text.holder, &record)?;
                    } else if store::has_peer_case(db, &writer)? {
                        store::mark_doubtful(db, &writer)?;
                    }
                }
            }
            Verdict::Refuted { agreeing, outvoted } => {
                self.settle_leases(db, job, results, &agreeing, &outvoted, now)?;
                store::restart_shard(db, at)?;
                self.record_failed_attempt(db, &results[0], now)?;
            }
            Verdict::SetAside(_) => unreachable!("the loop went on without this score"),
            Verdict::Unresolved => {
                mark_unpaid(db, results, "the results contradict each other")?;
                store::fail_shard(db, at)?;
                return Ok(Progress::Contradicted);
            }
        }
        Ok(Progress::Decided)
    }

    /// Go on with the results that waited for a verdict on an earlier one.
    fn resume_waiting(&self, db: &Connection, decided: &Decided, now: DateTime<Utc>) -> Result<()> {
        // There can be thousands of results, but only few jobs.
        let mut jobs = BTreeMap::new();
        for (holder, verdicts) in &decided.holders {
            let standing = standing_of(db, holder, verdicts.of_peer)?;
            let waiting = match standing {
                Standing::Trusted => store::waiting_results(db, holder, true)?,
                Standing::Doubted => store::waiting_results(db, holder, false)?,
                // Looking at all of them would cost their requesters a lot.
                Standing::Stopped => store::unseen_results(db, holder)?,
            };
            for lease in waiting {
                let job = match jobs.entry(lease.at.job_id.clone()) {
                    Entry::Occupied(known) => known.into_mut(),
                    Entry::Vacant(new) => new.insert(require_job(db, &lease.at.job_id)?),
                };
                let result = std::slice::from_ref(&lease);
                if standing == Standing::Stopped {
                    self.start_over(db, result, "there are too many open cases", now)?;
                } else {
                    let window = if standing == Standing::Doubted || verdicts.contradicted {
                        AuditWindow::Open
                    } else {
                        AuditWindow::Skipped
                    };
                    self.advance_shard(db, job, &lease.at, result, window, now)?;
                }
            }
        }
        for job_id in jobs.keys() {
            self.close_job(db, job_id, now)?;
        }
        Ok(())
    }

    /// Drop the results of a shard, so that somebody runs it again.
    fn start_over(
        &self,
        db: &Connection,
        results: &[LeaseRow],
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<()> {
        mark_unpaid(db, results, reason)?;
        store::restart_shard(db, &results[0].at)?;
        self.record_failed_attempt(db, &results[0], now)
    }

    /// Pay the workers who were right, and open a case against those who were not. The
    /// others gave an opinion that does not count.
    fn settle_leases(
        &self,
        db: &Connection,
        job: &Job,
        results: &[LeaseRow],
        agreeing: &[usize],
        outvoted: &[usize],
        now: DateTime<Utc>,
    ) -> Result<()> {
        for (index, lease) in results.iter().enumerate() {
            if agreeing.contains(&index) {
                self.pay(db, &job.requester_id, lease, now)?;
            } else if !outvoted.contains(&index) {
                let reason = "the score did not help to decide".to_string();
                conclude(db, lease, LeaseOutcome::Unpaid { reason })?;
            }
        }
        let mut blamed = BTreeSet::new();
        for &index in outvoted {
            let lease = &results[index];
            let (mut scores, mut completions) = (vec![], vec![]);
            // Only the account of a peer needs the evidence. After a rerun, it would name
            // every completion of the shard.
            if lease.is_from_peer() {
                let deciding = agreeing.iter().map(|&index| &results[index]);
                let given = deciding.filter(|lease| lease.scoring);
                scores = given.filter_map(|lease| lease.receipt.clone()).collect();
                completions = completions_to_score(job, &store::shard(db, &lease.at)?);
            }
            let outcome = LeaseOutcome::Refuted {
                scores,
                completions,
            };
            conclude(db, lease, outcome)?;
            if !blamed.insert(&lease.worker_id) {
                continue; // They wrote this text and scored it, which is one matter.
            }
            let open_cases = open_case(db, lease, now)?;
            tracing::warn!(
                worker = lease.worker_id,
                open_cases,
                job = lease.at.job_id,
                shard = lease.at.index,
                "others contradict this worker; an operator should look at it"
            );
        }
        Ok(())
    }

    /// Move a lease's quote from the requester to the worker, or to what this Guild owes
    /// theirs, which credits them.
    fn pay(
        &self,
        db: &Connection,
        requester_id: &str,
        lease: &LeaseRow,
        now: DateTime<Utc>,
    ) -> Result<()> {
        // Save in between: requester and worker may be the same member.
        let mut requester = require_member(db, requester_id)?;
        self.ledger
            .charge_reserved(&mut requester.account, lease.quoted_ncu, now)?;
        store::save_member(db, &requester)?;

        if !lease.is_from_peer() {
            let mut worker = require_member(db, &lease.worker_id)?;
            self.ledger
                .credit(&mut worker.account, lease.quoted_ncu, now)?;
            store::save_member(db, &worker)?;
        }
        let ncu = lease.quoted_ncu;
        conclude(db, lease, LeaseOutcome::Paid { ncu })
    }

    // ---- Peers ------------------------------------------------------------

    /// Include results waiting for a verdict. Those may still have to be paid.
    pub fn peer_status(&self, domain: &str) -> Result<PeerStatus> {
        self.config
            .peer(domain)
            .ok_or(BrokerError::NotFound("peer"))?;
        self.transact(|db| {
            let credit = store::borrowed::credit(db, domain)?;
            let received = store::received::latest(db, domain)?;
            Ok(PeerStatus {
                open_shards: store::open_leases_of(db, domain)?,
                open_cases: store::peer_record(db, domain)?.open_cases,
                publication_cases: store::borrowed::publication_cases(db, domain)?,
                pending_publications: store::borrowed::pending_publications(db, domain)?,
                owed_ncu: credit.owed_ncu,
                received: received.map(|(_, account)| (account.number, account.total_ncu)),
                working: store::borrowed::open(db, domain)?,
                held_ncu: credit.held_ncu,
                delivered_ncu: credit.delivered_ncu,
                written_off_ncu: credit.written_off_ncu,
                earnings: store::borrowed::earnings(db, domain)?,
            })
        })
    }

    /// What an operator should look at before closing a case against a peer.
    pub fn peer_case_file(&self, domain: &str) -> Result<CaseFile> {
        self.transact(|db| {
            let open_cases = store::peer_record(db, domain)?.open_cases;
            let file = case_file(db, domain, open_cases, store::peer_cases(db, domain)?)?;
            // It may have been a peer until the operator ended that. Or this is a mistake.
            if self.config.peer(domain).is_none() && file.lost.is_empty() {
                return Err(BrokerError::NotFound("peer"));
            }
            Ok(file)
        })
    }

    /// Close the case against a worker of a peer. The peer has to earn trust again.
    pub fn close_peer_case(&self, domain: &str, handle: &str) -> Result<()> {
        self.transact(|db| {
            let mut record = store::peer_record(db, domain)?;
            if !store::close_peer_case(db, domain, handle)? {
                return Err(BrokerError::NotFound("case"));
            }
            record.close_case();
            Ok(store::save_peer_record(db, domain, &record)?)
        })
    }

    /// What this Guild owes a peer, and what became of its results after the one with the
    /// number `after`.
    pub fn account_for(&self, domain: &str, after: u64) -> Result<SignedAccount> {
        let (peer, key) = self.peer(domain).ok_or(BrokerError::NotFound("peer"))?;
        // Leave room for both domains and the fixed fields, including the signature.
        let room = MAX_ACCOUNT_BYTES.saturating_sub(512 + self.config.domain.len() + domain.len());
        let (account, entries) =
            self.transact(|db| Ok(store::account_page(db, domain, after, room)?))?;
        Ok(account.sign(&self.config.domain, &peer.domain, entries, key))
    }

    // ---- Housekeeping -----------------------------------------------------

    /// Act on everything that depends on time passing. Call this regularly.
    pub fn tick(&self, now: DateTime<Utc>) -> Result<()> {
        self.transact(|db| {
            // Longer than necessary, because a clock can go back.
            store::forget_requests(db, now - MAX_REQUEST_AGE * 2)?;
            store::publications::overdue(db, now - peer_publications::TO_CLOSE)?;
            store::borrowed::expire(db, now)?;
            store::relay::expire_returns(db, now)?;
            self.sweep(db, now)
        })?;
        let audits = self.transact(|db| Self::expire_managed_audits(db, now.timestamp_millis()));
        let pending = self.outputs.pending();
        let cleanup = self.transact(|db| {
            // Nobody can start to use one of them in the meantime. If this is undone, the
            // next round deletes them again.
            let mut failure = None;
            for (id, output) in store::forget_unused_outputs(db, MAX_DELETED)? {
                if let Err(err) = self.outputs.remove(&output) {
                    store::set_lease_output(db, &id, &output)?;
                    failure.get_or_insert(err);
                }
            }
            // A different broker process can still be writing an active lease.
            let files = pending.unwrap_or_else(|err| {
                failure.get_or_insert(err);
                vec![]
            });
            for (id, path) in files {
                if store::has_ended(db, &id)?
                    && let Err(err) = std::fs::remove_file(path)
                    && err.kind() != io::ErrorKind::NotFound
                {
                    failure.get_or_insert(err);
                }
            }
            Ok(failure)
        });
        self.assemble_artifacts(now)?;
        self.transact(|db| {
            for mut row in store::overdue_escrows(db, now)? {
                let mut requester = require_member(db, &row.escrow.requester_id)?;
                self.ledger
                    .forfeit_escrow(&mut requester.account, &mut row.escrow, now)?;
                store::save_member(db, &requester)?;
                store::save_escrow(db, &row)?;
            }
            Ok(())
        })?;
        // A disk error still reaches the operator, after the other jobs have advanced.
        match cleanup? {
            Some(err) => Err(err.into()),
            None => audits,
        }
    }

    /// Lapse expired leases and stop waiting for opinions nobody gave.
    fn sweep(&self, db: &Connection, now: DateTime<Utc>) -> Result<()> {
        for lease in store::expired_leases(db, now)? {
            self.lapse(db, &lease, now)?;
        }
        // Thousands of windows can end at once.
        let (mut decided, mut jobs) = (Decided::default(), BTreeSet::new());
        for shard in store::shards_past_window(db, now)? {
            let results = store::submitted_leases(db, &shard.at)?;
            let job = require_job(db, &shard.at.job_id)?;
            let over = AuditWindow::Over;
            let progress = self.advance_shard(db, &job, &shard.at, &results, over, now)?;
            decided.add(&results, progress);
            jobs.insert(shard.at.job_id);
        }
        for job_id in &jobs {
            self.close_job(db, job_id, now)?;
        }
        self.resume_waiting(db, &decided, now)
    }

    fn lapse(&self, db: &Connection, lease: &LeaseRow, now: DateTime<Utc>) -> Result<()> {
        store::set_lease_state(db, &lease.id, LeaseState::Lapsed)?;
        self.record_failed_attempt(db, lease, now)
    }

    /// Count a first execution that came to nothing. The shard fails if there
    /// were too many, but not because of a single worker.
    fn record_failed_attempt(
        &self,
        db: &Connection,
        lease: &LeaseRow,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let (at, policy) = (&lease.at, &self.config.policy);
        let mut shard = store::shard(db, at)?;
        if shard.phase != Phase::Primary {
            return Ok(()); // The audit window bounds these.
        }
        let job = require_job(db, &at.job_id)?;
        let (holder, since) = (&lease.holder, now - ALONE_AFTER);
        let counts = store::failures_of(db, at, holder)? <= policy.failures_per_worker()
            || (!store::others_in_job(db, &job.id, holder, since)?
                && (job.submitted_at <= since
                    || !store::others_in_guild(db, &job, holder, since)?));
        if counts {
            shard.failed_attempts += 1;
            store::set_failed_attempts(db, at, shard.failed_attempts)?;
        }
        if shard.failed_attempts >= policy.max_failed_attempts || job.cancelled {
            store::fail_shard(db, at)?;
            self.close_job(db, &at.job_id, now)?;
        }
        Ok(())
    }

    /// Close the job if every shard is decided.
    fn close_job(&self, db: &Connection, job_id: &str, now: DateTime<Utc>) -> Result<()> {
        if !store::close_if_decided(db, job_id, now)? {
            return Ok(());
        }
        if store::shard_counts(db, job_id)?.verified == 0 {
            let mut row = store::escrow(db, job_id)?;
            let mut requester = require_member(db, &row.escrow.requester_id)?;
            self.ledger
                .release_escrow(&mut requester.account, &mut row.escrow, now)?;
            store::save_member(db, &requester)?;
            store::save_escrow(db, &row)?;
        }
        Ok(())
    }

    /// Hash the artifacts of newly closed jobs and start their publication
    /// clocks. Hashing can take a while, so it happens outside a transaction.
    fn assemble_artifacts(&self, now: DateTime<Utc>) -> Result<()> {
        for job_id in self.transact(|db| Ok(store::jobs_awaiting_artifact(db)?))? {
            let digests = self.transact(|db| Ok(store::verified_outputs(db, &job_id)?))?;
            let artifact = self.outputs.digest_of_concatenation(&digests)?;
            self.transact(|db| {
                if store::set_artifact(db, &job_id, &artifact)? {
                    let mut row = store::escrow(db, &job_id)?;
                    row.escrow.start_publication_window(now);
                    store::save_escrow(db, &row)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// What the broker learns from an output that has the right shape.
#[derive(Default)]
struct CheckedOutput {
    metrics: BTreeMap<String, f64>,
    /// The most tokens that each completion can have.
    most_tokens: Vec<u32>,
}

/// Where a shard stands after a look at its results.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Progress {
    /// It takes another opinion.
    Open,
    Decided,
    /// Somebody contradicts a result, but nobody can say who is right.
    Contradicted,
}

/// Holders of results that are no longer in question, so that later ones can go on.
#[derive(Default)]
struct Decided {
    holders: BTreeMap<String, Verdicts>,
}

/// What came of the results of one holder.
#[derive(Default)]
struct Verdicts {
    of_peer: bool,
    /// Whether one of them was contradicted, but nobody can say who is right.
    contradicted: bool,
}

impl Decided {
    fn add(&mut self, results: &[LeaseRow], progress: Progress) {
        for lease in results {
            let verdicts = self.holders.entry(lease.holder.clone()).or_default();
            verdicts.of_peer = lease.is_from_peer();
            verdicts.contradicted |= progress == Progress::Contradicted;
        }
    }
}

/// Why a Guild's state could not be opened.
#[derive(Debug, Error)]
pub enum OpenError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Key(#[from] CredentialsError),
    #[error("cannot open the Guild database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("cannot open the data directory: {0}")]
    Storage(#[from] io::Error),
    #[error("cannot set up downloads: {0}")]
    Inputs(#[from] InputError),
}

/// Parse a manifest and make sure that `requester`, a member of `guild`, wrote it for a
/// job there.
pub(crate) fn read_manifest(
    guild: &str,
    requester: &Identity,
    text: &str,
    signature: &str,
) -> Result<JobManifest> {
    let manifest = parse_manifest_toml(text)?;
    // Leave room for the publication report as well as the list in one signed answer.
    if manifest.scheduling.peers && manifest.shard_count() > 100_000 {
        return Err(invalid("a shared job can have at most 100000 shards"));
    }
    if manifest.metadata.guild != guild {
        return Err(invalid(format!("metadata.guild must be '{guild}'")));
    }
    if manifest.metadata.author != requester.handle {
        return Err(invalid(format!(
            "metadata.author must be '{}', who submitted the job",
            requester.handle
        )));
    }
    let payload = manifest_payload(guild, text);
    verify_signature(&requester.public_key, &payload, signature)
        .map_err(|err| BrokerError::Unauthorized(format!("manifest signature: {err}")))?;
    Ok(manifest)
}

pub(crate) fn check_price(policy: &BrokerPolicy, manifest: &JobManifest) -> Result<()> {
    let price = manifest.scheduling.ncu_per_shard;
    if (policy.min_ncu_per_shard..=policy.max_ncu_per_shard).contains(&price) {
        return Ok(());
    }
    Err(invalid(format!(
        "scheduling.ncu_per_shard must be between {} and {} in this Guild",
        policy.min_ncu_per_shard, policy.max_ncu_per_shard
    )))
}

fn secure_sample() -> io::Result<f64> {
    let random = getrandom::u64().map_err(|err| io::Error::other(err.to_string()))?;
    // The top 53 bits give every representable multiple of 2^-53 in [0, 1).
    Ok((random >> 11) as f64 / (1_u64 << 53) as f64)
}

/// Open a case against whoever lost a verdict. Returns how many the member, or the peer,
/// has now.
///
/// A worker of a peer has no more than one. An honest Guild with one cheat among its
/// members has time to act then.
fn open_case(db: &Connection, lease: &LeaseRow, now: DateTime<Utc>) -> Result<u32> {
    let Some(worker) = lease.foreign_worker() else {
        let mut member = require_member(db, &lease.worker_id)?;
        member.open_cases = member.open_cases.saturating_add(1);
        store::save_member(db, &member)?;
        return Ok(member.open_cases);
    };
    if store::open_peer_case(db, &worker, now)? {
        store::mark_doubtful(db, &worker)?;
    }
    Ok(store::peer_record(db, &lease.holder)?.open_cases)
}

/// Record what became of a result. If it is from a peer, its account says so, too.
fn conclude(db: &Connection, lease: &LeaseRow, outcome: LeaseOutcome) -> Result<()> {
    let state = match outcome {
        LeaseOutcome::Paid { .. } => LeaseState::Paid,
        LeaseOutcome::Refuted { .. } => LeaseState::Outvoted,
        LeaseOutcome::Unpaid { .. } => LeaseState::Unpaid,
    };
    store::set_lease_state(db, &lease.id, state)?;
    if lease.is_from_peer() {
        let mut account = store::account(db, &lease.holder)?;
        let entry = account.add(&lease.id, outcome)?;
        store::insert_account_entry(db, &lease.holder, &account, &entry)?;
    }
    Ok(())
}

fn case_file(
    db: &Connection,
    holder: &str,
    open_cases: u32,
    workers: Vec<(String, DateTime<Utc>)>,
) -> Result<CaseFile> {
    let lost = store::contradicted_leases(db, holder)?
        .into_iter()
        .map(|lease| LostVerdict {
            job_id: lease.at.job_id,
            shard_index: lease.at.index,
            worker_id: lease.worker_id,
            handed_in_at: lease.expires_at,
            scored: lease.scoring,
            is_undecided: lease.state != LeaseState::Outvoted,
            output_sha256: lease.output_sha256.unwrap_or_default(),
        });
    Ok(CaseFile {
        open_cases,
        workers,
        lost: lost.collect(),
        unaudited: store::unaudited_results(db, holder)?,
    })
}

fn mark_unpaid(db: &Connection, results: &[LeaseRow], reason: &str) -> Result<()> {
    for lease in results {
        let reason = reason.to_string();
        conclude(db, lease, LeaseOutcome::Unpaid { reason })?;
    }
    Ok(())
}

/// What the results of a shard say, and what the Guild knows about whoever handed them in.
fn submissions<'a>(db: &Connection, results: &'a [LeaseRow]) -> Result<Vec<Submission<'a>>> {
    let mut submissions = Vec::with_capacity(results.len());
    for lease in results {
        let trusted = standing_of(db, &lease.holder, lease.is_from_peer())? == Standing::Trusted;
        if let Some(receipt) = &lease.receipt {
            submissions.push(Submission {
                receipt,
                trusted,
                from_peer: lease.is_from_peer(),
                set_aside: lease.set_aside,
            });
        }
    }
    Ok(submissions)
}

/// Places of the completions that scorers of a shard have to look at.
fn completions_to_score(job: &Job, shard: &Shard) -> Vec<u32> {
    let all = || (0..job.manifest.completions(shard.at.index)).collect();
    shard.to_score.clone().unwrap_or_else(all)
}

/// Check the same labels and shape on both sides of a peering.
fn check_text(
    workload: &WorkloadSpec,
    items: std::ops::Range<u32>,
    answers: &[f64],
    bytes: &[u8],
) -> Result<CheckedOutput> {
    // An output that nobody can score would pass as unaudited.
    let params = GenerationParams::from_workload(workload).map_err(invalid)?;
    let encoder = ShardEncoder {
        items,
        rollouts_per_prompt: params.rollouts_per_prompt,
        verifier: workload.verifier.as_ref().zip(Some(answers)),
    };
    let (completions, metrics) = encoder
        .check(bytes)
        .map_err(|err| invalid(format!("the output is wrong: {err}")))?;
    let most_tokens = completions
        .iter()
        .map(|completion| most_tokens(completion, params.max_tokens))
        .collect();
    Ok(CheckedOutput {
        metrics,
        most_tokens,
    })
}

fn check_receipt(
    worker: &Identity,
    job: &Job,
    lease: &LeaseRow,
    shard: &Shard,
    receipt: &ShardReceipt,
) -> Result<()> {
    if receipt.worker != *worker
        || receipt.lease_id != lease.id
        || receipt.job_id != lease.at.job_id
        || receipt.shard_index != lease.at.index
        || receipt.runtime != lease.runtime
    {
        return Err(invalid("the receipt does not match the lease"));
    }
    receipt
        .verify_signature()
        .map_err(|err| BrokerError::Unauthorized(format!("receipt signature: {err}")))?;
    if lease.output_sha256.as_ref() != Some(&receipt.output_sha256) {
        return Err(conflict(NO_OUTPUT));
    }
    let completions = if lease.scoring {
        completions_to_score(job, shard).len()
    } else {
        0
    };
    if receipt.scores.len() != completions {
        return Err(invalid(format!(
            "the receipt has {} scores instead of {completions}",
            receipt.scores.len()
        )));
    }
    Ok(())
}

/// An empty worker offer means all kinds. An empty intersection means none.
pub(crate) fn peer_offer(peer: &PeerConfig, offer: &LeaseRequest) -> Option<LeaseRequest> {
    let primitives: Vec<_> = peer
        .primitives
        .iter()
        .copied()
        .filter(|kind| accepts(offer, *kind))
        .collect();
    (!primitives.is_empty()).then(|| LeaseRequest {
        primitives,
        runtimes: offer.runtimes.clone(),
        vram_gb: offer.vram_gb,
    })
}

pub(crate) fn accepts(offer: &LeaseRequest, primitive: WorkloadPrimitive) -> bool {
    offer.primitives.is_empty() || offer.primitives.contains(&primitive)
}

/// Reuse the protocol's own membership rules.
fn check_identity(guild: &str, identity: &Identity) -> Result<()> {
    Guild::new(guild)
        .vouch_member(identity.clone())
        .map_err(|err| invalid(err.to_string()))
}

fn require_member(db: &Connection, id: &str) -> Result<Member> {
    store::member(db, id)?.ok_or(BrokerError::NotFound("member"))
}

/// How far the Guild relies on a member or a peer, see [`LeaseRow::holder`].
fn standing_of(db: &Connection, holder: &str, is_peer: bool) -> Result<Standing> {
    if is_peer {
        Ok(store::peer_record(db, holder)?.standing())
    } else {
        Ok(require_member(db, holder)?.standing())
    }
}

/// Who has to sign the receipt of a lease.
fn worker_of(db: &Connection, lease: &LeaseRow) -> Result<Identity> {
    match lease.foreign_worker() {
        Some(worker) => Ok(worker),
        None => Ok(require_member(db, &lease.worker_id)?.identity),
    }
}

fn require_job(db: &Connection, id: &str) -> Result<Job> {
    store::job(db, id)?.ok_or(BrokerError::NotFound("job"))
}

fn require_own_job(db: &Connection, requester_id: &str, job_id: &str) -> Result<Job> {
    let job = require_job(db, job_id)?;
    if job.requester_id == requester_id {
        Ok(job)
    } else {
        Err(BrokerError::Unauthorized(
            "only the requester may do this".to_string(),
        ))
    }
}

/// The lease of this member or peer, provided it has neither ended nor expired.
fn require_active_lease(
    db: &Connection,
    holder: &str,
    lease_id: &str,
    now: DateTime<Utc>,
) -> Result<LeaseRow> {
    let lease = store::lease(db, lease_id)?
        .filter(|lease| lease.holder == holder)
        .ok_or(BrokerError::NotFound("lease"))?;
    if lease.state != LeaseState::Active || lease.expires_at <= now {
        return Err(conflict("the lease is no longer active"));
    }
    Ok(lease)
}

fn job_view(db: &Connection, job: &Job) -> Result<JobStatus> {
    view_with_escrow(db, job, store::escrow(db, &job.id)?)
}

fn view_with_escrow(db: &Connection, job: &Job, row: EscrowRow) -> Result<JobStatus> {
    let EscrowRow { escrow, claim } = row;
    Ok(JobStatus {
        job_id: job.id.clone(),
        name: job.manifest.metadata.name.clone(),
        requester_id: job.requester_id.clone(),
        submitted_at: job.submitted_at,
        cancelled: job.cancelled,
        closed_at: job.closed_at,
        shards: store::shard_counts(db, &job.id)?,
        given_up: store::times_given_up(db, &job.id)?,
        artifact_sha256: job.artifact_sha256.clone(),
        escrow: EscrowView {
            status: escrow.status,
            locked_ncu: escrow.locked_ncu,
            publish_target: escrow.publish_target_uri,
            deadline: escrow.deadline,
            problem: claim.as_ref().and_then(|claim| claim.problem.clone()),
            claim: claim.map(|claim| claim.report),
        },
    })
}
