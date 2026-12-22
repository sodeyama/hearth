//! Non-transferable Mutual Credit ledger and Openness Escrow engine.
//!
//! Invariants:
//! - Credits cannot be transferred, sold, or minted without verified compute.
//! - Positive NCU balances decay exponentially to prevent priority hoarding.
//! - Negative balances (overdraft debt) do not decay and must be repaid.
//! - Compute requesters lock collateral in an [`OpennessEscrow`] until outputs
//!   are publicly published under an approved open license.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use thiserror::Error;

use crate::models::{ComputeCredit, OpennessEscrow};

/// Errors emitted when a credit or escrow operation violates ledger invariants.
#[derive(Debug, Error)]
pub enum LedgerError {
    #[error("invalid ledger parameter: {0}")]
    InvalidParameter(&'static str),

    #[error(
        "requester '{requester_id}' would exceed overdraft limit ({projected:.2} < {limit:.2} NCU)"
    )]
    OverdraftExceeded {
        requester_id: String,
        projected: f64,
        limit: f64,
    },

    #[error("requester '{0}' is suspended due to an unsettled Openness Escrow")]
    RequesterSuspended(String),

    #[error("escrow already exists for job '{0}'")]
    EscrowAlreadyExists(String),

    #[error("unknown escrow for job '{0}'")]
    EscrowNotFound(String),

    #[error("escrow for job '{0}' is already finalized")]
    EscrowAlreadyFinalized(String),

    #[error("cannot forfeit escrow for job '{0}' before its publication deadline")]
    EscrowNotExpired(String),
}

/// NaN compares false against every bound, so a single NaN entry would disable
/// the overdraft check for good. Amounts must be finite as well as positive.
fn is_positive_ncu(amount: f64) -> bool {
    amount.is_finite() && amount > 0.0
}

/// Guild-scoped mutual credit ledger tracking NCU balances and Openness Escrows.
#[derive(Debug, Clone)]
pub struct MutualCreditLedger {
    half_life_days: f64,
    default_overdraft_limit: f64,
    balances: HashMap<String, ComputeCredit>,
    escrows: HashMap<String, OpennessEscrow>,
    suspended_requesters: HashSet<String>,
}

impl Default for MutualCreditLedger {
    fn default() -> Self {
        Self::new(30.0, -25.0).expect("default ledger parameters are valid")
    }
}

impl MutualCreditLedger {
    /// Create a new ledger with an explicit positive-balance half-life and overdraft floor.
    pub fn new(half_life_days: f64, default_overdraft_limit: f64) -> Result<Self, LedgerError> {
        if !half_life_days.is_finite() || half_life_days <= 0.0 {
            return Err(LedgerError::InvalidParameter(
                "half_life_days must be finite and > 0",
            ));
        }
        if !default_overdraft_limit.is_finite() || default_overdraft_limit > 0.0 {
            return Err(LedgerError::InvalidParameter(
                "default_overdraft_limit must be finite and <= 0",
            ));
        }

        Ok(Self {
            half_life_days,
            default_overdraft_limit,
            balances: HashMap::new(),
            escrows: HashMap::new(),
            suspended_requesters: HashSet::new(),
        })
    }

    /// Return a member's current effective (time-decayed) NCU balance.
    #[must_use]
    pub fn balance_of(&self, member_id: &str, now: DateTime<Utc>) -> f64 {
        self.balances
            .get(member_id)
            .map_or(0.0, |entry| entry.effective_balance(now))
    }

    /// Mint non-transferable NCU for verified shard execution.
    pub fn credit_verified_work(
        &mut self,
        worker_id: &str,
        ncu_earned: f64,
        now: DateTime<Utc>,
    ) -> Result<f64, LedgerError> {
        if !is_positive_ncu(ncu_earned) {
            return Err(LedgerError::InvalidParameter(
                "ncu_earned must be finite and strictly positive",
            ));
        }

        let updated = self.balance_of(worker_id, now) + ncu_earned;
        self.balances.insert(
            worker_id.to_string(),
            ComputeCredit {
                ncu_balance: updated,
                last_updated: now,
                half_life_days: self.half_life_days,
            },
        );
        Ok(updated)
    }

    /// Debit NCU from a requester for completed shards or escrow collateral.
    pub fn charge_compute(
        &mut self,
        requester_id: &str,
        ncu_spent: f64,
        now: DateTime<Utc>,
    ) -> Result<f64, LedgerError> {
        if !is_positive_ncu(ncu_spent) {
            return Err(LedgerError::InvalidParameter(
                "ncu_spent must be finite and strictly positive",
            ));
        }

        let projected = self.balance_of(requester_id, now) - ncu_spent;
        if projected < self.default_overdraft_limit {
            return Err(LedgerError::OverdraftExceeded {
                requester_id: requester_id.to_string(),
                projected,
                limit: self.default_overdraft_limit,
            });
        }

        self.balances.insert(
            requester_id.to_string(),
            ComputeCredit {
                ncu_balance: projected,
                last_updated: now,
                half_life_days: self.half_life_days,
            },
        );
        Ok(projected)
    }

    /// Compute tit-for-tat queue priority score for scheduling.
    #[must_use]
    pub fn priority_score(&self, member_id: &str, now: DateTime<Utc>) -> f64 {
        (self.balance_of(member_id, now) * 10_000.0).round() / 10_000.0
    }

    /// Lock collateral NCU until the job's open artifact is publicly verified.
    #[allow(clippy::too_many_arguments)]
    pub fn lock_openness_escrow(
        &mut self,
        job_id: impl Into<String>,
        requester_id: &str,
        collateral_ncu: f64,
        publish_target_uri: impl Into<String>,
        license_name: impl Into<String>,
        deadline_hours: u32,
        now: DateTime<Utc>,
    ) -> Result<OpennessEscrow, LedgerError> {
        if self.suspended_requesters.contains(requester_id) {
            return Err(LedgerError::RequesterSuspended(requester_id.to_string()));
        }

        let job_id = job_id.into();
        if self.escrows.contains_key(&job_id) {
            return Err(LedgerError::EscrowAlreadyExists(job_id));
        }

        let available = self.balance_of(requester_id, now).max(0.0);
        self.charge_compute(requester_id, collateral_ncu, now)?;

        let escrow = OpennessEscrow {
            job_id: job_id.clone(),
            requester_id: requester_id.to_string(),
            locked_ncu: collateral_ncu,
            decaying_ncu: collateral_ncu.min(available),
            locked_at: now,
            publish_target_uri: publish_target_uri.into(),
            license: license_name.into(),
            deadline: now + Duration::hours(i64::from(deadline_hours)),
            settled: false,
            forfeited: false,
            published_digest: None,
        };
        self.escrows.insert(job_id, escrow.clone());
        Ok(escrow)
    }

    /// Release escrowed collateral once the artifact is published publicly with a
    /// verified content digest before the deadline. The refund is
    /// [`OpennessEscrow::refundable_ncu`], not the nominal amount locked.
    pub fn settle_openness_escrow(
        &mut self,
        job_id: &str,
        published_digest: &str,
        now: DateTime<Utc>,
    ) -> Result<OpennessEscrow, LedgerError> {
        if published_digest.trim().is_empty() {
            return Err(LedgerError::InvalidParameter(
                "published_digest must be non-empty",
            ));
        }

        let (requester_id, refund, deadline) = {
            let escrow = self
                .escrows
                .get(job_id)
                .ok_or_else(|| LedgerError::EscrowNotFound(job_id.to_string()))?;
            if escrow.settled || escrow.forfeited {
                return Err(LedgerError::EscrowAlreadyFinalized(job_id.to_string()));
            }
            (
                escrow.requester_id.clone(),
                escrow.refundable_ncu(now, self.half_life_days),
                escrow.deadline,
            )
        };

        if now > deadline {
            return self.forfeit_expired_escrow(job_id, now);
        }

        self.credit_verified_work(&requester_id, refund, now)?;
        let escrow = self
            .escrows
            .get_mut(job_id)
            .expect("escrow existence already verified");
        escrow.settled = true;
        escrow.published_digest = Some(published_digest.to_string());
        Ok(escrow.clone())
    }

    /// Forfeit escrowed collateral and suspend the requester when an artifact
    /// fails to publish openly before its deadline.
    pub fn forfeit_expired_escrow(
        &mut self,
        job_id: &str,
        now: DateTime<Utc>,
    ) -> Result<OpennessEscrow, LedgerError> {
        let escrow = self
            .escrows
            .get_mut(job_id)
            .ok_or_else(|| LedgerError::EscrowNotFound(job_id.to_string()))?;

        if escrow.settled || escrow.forfeited {
            return Err(LedgerError::EscrowAlreadyFinalized(job_id.to_string()));
        }
        if now <= escrow.deadline {
            return Err(LedgerError::EscrowNotExpired(job_id.to_string()));
        }

        escrow.forfeited = true;
        self.suspended_requesters
            .insert(escrow.requester_id.clone());
        Ok(escrow.clone())
    }

    /// Return `true` if the requester is currently suspended from submitting new jobs.
    #[must_use]
    pub fn is_suspended(&self, requester_id: &str) -> bool {
        self.suspended_requesters.contains(requester_id)
    }
}
