//! Federated Guild registry, bilateral peering agreements, and trust slashing.
//!
//! Instead of an anonymous global swarm, Guilds vouch for their own members
//! and establish bilateral peering contracts. When a worker submits forged or
//! poisoned shards, its home Guild absorbs a federation trust penalty—creating
//! a strong structural incentive for local self-policing.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::ledger::{LedgerError, MutualCreditLedger};
use crate::manifest::has_verifiable_identity_handle;
use crate::models::{Identity, ShardReceipt, ShardStatus, WorkloadPrimitive};
use crate::signing::{SignatureError, validate_public_key};
use crate::verifier::ShardVerifier;

/// Errors returned by Guild membership or federation routing operations.
#[derive(Debug, Error)]
pub enum FederationError {
    #[error("identity '{identity}' does not belong to Guild '{guild}'")]
    GuildMismatch { identity: String, guild: String },

    #[error("handle '{0}' is not verifiable; anonymous members are prohibited")]
    UnverifiableHandle(String),

    #[error("unknown Guild '{0}' in federation router")]
    UnknownGuild(String),

    #[error("'{identity}' is not vouched for by Guild '{guild}'")]
    NotVouched { identity: String, guild: String },

    #[error("shard {shard_index} of job '{job_id}' is already settled")]
    ShardAlreadySettled { job_id: String, shard_index: u32 },

    #[error("'{worker}' already failed verification on shard {shard_index} of job '{job_id}'")]
    ReceiptAlreadyRejected {
        worker: String,
        job_id: String,
        shard_index: u32,
    },

    #[error("Guild '{local}' has no peering agreement with '{remote}'")]
    NotPeered { local: String, remote: String },

    #[error("peering with '{remote}' is suspended or does not allow {primitive}")]
    PeeringRefused {
        remote: String,
        primitive: WorkloadPrimitive,
    },

    #[error("settling {ncu:.2} NCU would exceed the bilateral credit limit with '{remote}'")]
    BilateralLimitExceeded { remote: String, ncu: f64 },

    #[error("identity '{identity}' has an unusable public key: {reason}")]
    InvalidPublicKey {
        identity: String,
        reason: SignatureError,
    },

    #[error("receipt from '{worker}' is not authentic: {reason}")]
    InvalidSignature {
        worker: String,
        reason: SignatureError,
    },

    #[error("audit from '{0}' used an undeclared runtime or lacks the compared metric")]
    InadmissibleAudit(String),

    #[error("audit receipt covers a different shard than the primary receipt")]
    AuditShardMismatch,

    #[error("'{0}' cannot audit its own shard")]
    SelfAudit(String),

    #[error("ledger error during shard settlement: {0}")]
    Ledger(#[from] LedgerError),
}

/// Bilateral federation contract between two autonomous Guilds.
#[derive(Debug, Clone)]
pub struct PeeringAgreement {
    pub local_guild: String,
    pub remote_guild: String,
    pub trust_score: f64,
    pub bilateral_credit_limit: f64,
    /// Positive values indicate the remote Guild has contributed net compute to local.
    pub net_ncu_flow: f64,
    pub allowed_primitives: BTreeSet<WorkloadPrimitive>,
    pub min_trust_threshold: f64,
}

impl PeeringAgreement {
    /// Peering automatically suspends when trust drops below `min_trust_threshold`.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.trust_score >= self.min_trust_threshold
    }

    /// Check trust health and the primitive allowlist.
    #[must_use]
    pub fn permits(&self, primitive: WorkloadPrimitive) -> bool {
        self.is_active() && self.allowed_primitives.contains(&primitive)
    }

    /// Check that `ncu` more remote compute stays within the bilateral credit limit.
    #[must_use]
    pub fn has_credit_for(&self, ncu: f64) -> bool {
        (self.net_ncu_flow + ncu).abs() <= self.bilateral_credit_limit
    }

    /// Check trust health, primitive allowlist, and bilateral credit bounds.
    #[must_use]
    pub fn can_accept_shard(&self, primitive: WorkloadPrimitive, estimated_ncu: f64) -> bool {
        self.permits(primitive) && self.has_credit_for(estimated_ncu)
    }
}

/// An autonomous Hearth Guild (university lab, OSS collective, or research circle).
#[derive(Debug, Clone)]
pub struct Guild {
    pub domain: String,
    pub members: HashMap<String, Identity>,
    pub ledger: MutualCreditLedger,
    pub peers: HashMap<String, PeeringAgreement>,
}

impl Guild {
    /// Create a new Guild with default mutual credit parameters (30d half-life, -25 NCU overdraft).
    #[must_use]
    pub fn new(domain: impl Into<String>) -> Self {
        Self {
            domain: domain.into(),
            members: HashMap::new(),
            ledger: MutualCreditLedger::default(),
            peers: HashMap::new(),
        }
    }

    /// Register an accountable identity under this Guild's trust boundary.
    pub fn vouch_member(&mut self, identity: Identity) -> Result<(), FederationError> {
        if identity.guild_domain != self.domain {
            return Err(FederationError::GuildMismatch {
                identity: identity.canonical_id(),
                guild: self.domain.clone(),
            });
        }
        if !has_verifiable_identity_handle(&identity.handle) {
            return Err(FederationError::UnverifiableHandle(identity.handle));
        }
        validate_public_key(&identity.public_key).map_err(|reason| {
            FederationError::InvalidPublicKey {
                identity: identity.canonical_id(),
                reason,
            }
        })?;
        self.members.insert(identity.canonical_id(), identity);
        Ok(())
    }

    /// Return `true` if this exact identity, public key included, is a member.
    #[must_use]
    pub fn vouches_for(&self, identity: &Identity) -> bool {
        self.members.get(&identity.canonical_id()) == Some(identity)
    }

    /// Establish a bilateral peering agreement with a remote Guild domain.
    pub fn peer_with(
        &mut self,
        remote_domain: impl Into<String>,
        initial_trust: f64,
        bilateral_credit_limit: f64,
    ) -> &PeeringAgreement {
        let remote_domain = remote_domain.into();
        let agreement = PeeringAgreement {
            local_guild: self.domain.clone(),
            remote_guild: remote_domain.clone(),
            trust_score: initial_trust,
            bilateral_credit_limit,
            net_ncu_flow: 0.0,
            allowed_primitives: WorkloadPrimitive::all().into_iter().collect(),
            min_trust_threshold: 0.40,
        };
        self.peers.insert(remote_domain.clone(), agreement);
        self.peers
            .get(&remote_domain)
            .expect("inserted peering agreement must exist")
    }
}

/// A completed shard submitted for verification and NCU settlement.
#[derive(Debug, Clone, Copy)]
pub struct ShardSettlement<'a> {
    pub requester_guild: &'a str,
    pub requester_id: &'a str,
    /// Primitive declared by the job manifest.
    pub primitive: WorkloadPrimitive,
    /// Price fixed when the shard was leased. Workers do not name their own.
    pub quoted_ncu: f64,
    pub primary: &'a ShardReceipt,
    pub audit: Option<&'a ShardReceipt>,
}

/// Shard identity. Job IDs are only unique within the requesting Guild.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ShardKey {
    guild: String,
    job_id: String,
    shard_index: u32,
}

/// Coordinates cross-guild shard verification, NCU settlement, and Guild-level
/// trust slashing when a worker submits fraudulent or poisoned output.
#[derive(Debug)]
pub struct FederationRouter {
    pub guilds: HashMap<String, Guild>,
    pub slash_penalty: f64,
    settled_shards: HashSet<ShardKey>,
    /// Workers whose receipt for a shard already failed verification.
    rejected_receipts: HashSet<(ShardKey, String)>,
}

impl FederationRouter {
    /// Construct a new router over a set of federated Guilds.
    #[must_use]
    pub fn new(guilds: impl IntoIterator<Item = Guild>, slash_penalty: f64) -> Self {
        let map = guilds
            .into_iter()
            .map(|guild| (guild.domain.clone(), guild))
            .collect();
        Self {
            guilds: map,
            slash_penalty,
            settled_shards: HashSet::new(),
            rejected_receipts: HashSet::new(),
        }
    }

    fn require_vouched(&self, identity: &Identity) -> Result<(), FederationError> {
        let guild = self
            .guilds
            .get(&identity.guild_domain)
            .ok_or_else(|| FederationError::UnknownGuild(identity.guild_domain.clone()))?;
        if guild.vouches_for(identity) {
            Ok(())
        } else {
            Err(FederationError::NotVouched {
                identity: identity.canonical_id(),
                guild: guild.domain.clone(),
            })
        }
    }

    /// The worker is vouched for and signed this receipt with its registered key.
    fn require_authentic(&self, receipt: &ShardReceipt) -> Result<(), FederationError> {
        self.require_vouched(&receipt.worker)?;
        receipt
            .verify_signature()
            .map_err(|reason| FederationError::InvalidSignature {
                worker: receipt.worker.canonical_id(),
                reason,
            })
    }

    /// An audit only counts when an accountable third party re-ran the same shard.
    fn require_independent_audit(
        &self,
        primary: &ShardReceipt,
        audit: &ShardReceipt,
    ) -> Result<(), FederationError> {
        if audit.job_id != primary.job_id || audit.shard_index != primary.shard_index {
            return Err(FederationError::AuditShardMismatch);
        }
        // The same person may be vouched by several Guilds, so compare the
        // handle and key rather than the Guild-scoped canonical ID.
        if audit.worker.handle == primary.worker.handle
            || audit.worker.public_key == primary.worker.public_key
        {
            return Err(FederationError::SelfAudit(audit.worker.canonical_id()));
        }
        self.require_authentic(audit)
    }

    /// Verify a shard receipt and settle NCU across the requester's and worker's Guilds.
    ///
    /// If verification fails (`Disputed` or `Rejected`), the worker earns zero credit
    /// and its home Guild's peering `trust_score` is slashed.
    ///
    /// Inadmissible receipts return an error and leave every ledger and trust
    /// score untouched. A shard pays out once, and each worker gets one verdict
    /// per shard, so replaying a receipt neither pays nor slashes again.
    pub fn settle_shard(
        &mut self,
        settlement: ShardSettlement<'_>,
        verifier: &ShardVerifier,
        now: DateTime<Utc>,
    ) -> Result<ShardStatus, FederationError> {
        let ShardSettlement {
            requester_guild,
            requester_id,
            primitive,
            quoted_ncu,
            primary,
            audit,
        } = settlement;
        let worker_guild = primary.worker.guild_domain.as_str();
        let is_cross_guild = worker_guild != requester_guild;

        let home = self
            .guilds
            .get(requester_guild)
            .ok_or_else(|| FederationError::UnknownGuild(requester_guild.to_string()))?;
        if !home.members.contains_key(requester_id) {
            return Err(FederationError::NotVouched {
                identity: requester_id.to_string(),
                guild: requester_guild.to_string(),
            });
        }
        self.require_authentic(primary)?;
        if let Some(audit) = audit {
            self.require_independent_audit(primary, audit)?;
            if !verifier.is_admissible_audit(audit) {
                return Err(FederationError::InadmissibleAudit(
                    audit.worker.canonical_id(),
                ));
            }
        }
        if is_cross_guild {
            let peering =
                home.peers
                    .get(worker_guild)
                    .ok_or_else(|| FederationError::NotPeered {
                        local: requester_guild.to_string(),
                        remote: worker_guild.to_string(),
                    })?;
            if !peering.permits(primitive) {
                return Err(FederationError::PeeringRefused {
                    remote: worker_guild.to_string(),
                    primitive,
                });
            }
        }

        let shard = ShardKey {
            guild: requester_guild.to_string(),
            job_id: primary.job_id.clone(),
            shard_index: primary.shard_index,
        };
        if self.settled_shards.contains(&shard) {
            return Err(FederationError::ShardAlreadySettled {
                job_id: shard.job_id,
                shard_index: shard.shard_index,
            });
        }
        let attempt = (shard, primary.worker.canonical_id());
        if self.rejected_receipts.contains(&attempt) {
            let (shard, worker) = attempt;
            return Err(FederationError::ReceiptAlreadyRejected {
                worker,
                job_id: shard.job_id,
                shard_index: shard.shard_index,
            });
        }

        let status = verifier.verify(primary, audit);
        let home = self
            .guilds
            .get_mut(requester_guild)
            .expect("requester guild checked");

        if status != ShardStatus::Verified {
            // Withhold the reward and slash trust. This comes before the credit
            // limit so that a full credit line does not shield forged work.
            if let Some(peering) = home.peers.get_mut(worker_guild) {
                let slashed = (peering.trust_score - self.slash_penalty).max(0.0);
                peering.trust_score = (slashed * 10_000.0).round() / 10_000.0;
            }
            self.rejected_receipts.insert(attempt);
            return Ok(status);
        }

        let mut peering = home.peers.get_mut(worker_guild);
        if let Some(peering) = &peering
            && !peering.has_credit_for(quoted_ncu)
        {
            return Err(FederationError::BilateralLimitExceeded {
                remote: worker_guild.to_string(),
                ncu: quoted_ncu,
            });
        }
        home.ledger.charge_compute(requester_id, quoted_ncu, now)?;
        if let Some(peering) = &mut peering {
            peering.net_ncu_flow += quoted_ncu;
            peering.trust_score = (peering.trust_score + 0.01).min(1.0);
        }

        self.guilds
            .get_mut(worker_guild)
            .expect("worker guild checked")
            .ledger
            .credit_verified_work(&primary.worker.canonical_id(), quoted_ncu, now)?;
        self.settled_shards.insert(attempt.0);
        Ok(status)
    }
}
