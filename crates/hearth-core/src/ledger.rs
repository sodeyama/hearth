//! Non-transferable mutual credit and the Openness Escrow.
//!
//! [`LedgerPolicy`] holds the rules as pure transitions over an [`Account`] and
//! an [`OpennessEscrow`], so an in-memory simulation and a database-backed
//! broker enforce exactly the same ones. [`MutualCreditLedger`] is the
//! in-memory version.
//!
//! Invariants:
//! - Credits cannot be transferred, sold, or minted without verified compute.
//! - Positive NCU balances decay exponentially to prevent priority hoarding.
//! - Negative balances (overdraft debt) do not decay and must be repaid.
//! - Compute requesters lock collateral in an [`OpennessEscrow`] until outputs
//!   are publicly published under an approved open license.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::models::{Account, EscrowStatus, OpennessEscrow, decay_factor};

pub mod window;

/// Errors emitted when a credit or escrow operation violates ledger invariants.
#[derive(Debug, Error)]
pub enum LedgerError {
    #[error("invalid ledger parameter: {0}")]
    InvalidParameter(&'static str),

    #[error("balance would fall to {projected:.2} NCU, below the overdraft limit of {limit:.2}")]
    OverdraftExceeded { projected: f64, limit: f64 },

    #[error("requester is suspended due to an unsettled Openness Escrow")]
    RequesterSuspended,

    #[error("escrow already exists for job '{0}'")]
    EscrowAlreadyExists(String),

    #[error("unknown escrow for job '{0}'")]
    EscrowNotFound(String),

    #[error("escrow for job '{0}' is already finalized")]
    EscrowAlreadyFinalized(String),

    #[error("the publication deadline for job '{0}' has passed")]
    PublicationTooLate(String),

    #[error("cannot forfeit escrow for job '{0}' before its publication deadline")]
    EscrowNotExpired(String),
}

/// NaN compares false against every bound, so a single NaN entry would disable
/// the overdraft check for good. Amounts must be finite as well as positive.
fn is_positive_ncu(amount: f64) -> bool {
    amount.is_finite() && amount > 0.0
}

/// What a working Guild counts against its limit for one peer (RFC-0008 §6.2).
/// All four amounts come from local records. What the peer says it paid is immaterial.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PeerCredit {
    /// Quotes of all deliveries, even those that the peer never acknowledged.
    pub delivered_ncu: f64,
    /// Quotes of leases still in hand.
    pub held_ncu: f64,
    /// What this Guild itself has promised the peer on its signed account.
    pub owed_ncu: f64,
    pub written_off_ncu: f64,
}

/// Use whole decimal units for local quotes when both values round-trip in
/// those units and their sum fits the integer precision of f64. Otherwise keep
/// the original precision. Never give a peer a blanket tolerance above the cap.
/// Signed accounts still add binary values in order on both machines.
fn add_quotes(a: f64, b: f64) -> f64 {
    const EXACT: f64 = (1_u64 << f64::MANTISSA_DIGITS) as f64;
    let mut scale = 1.0;
    for _ in 0..=15 {
        let x = (a * scale).round();
        let y = (b * scale).round();
        if x.abs() > EXACT || y.abs() > EXACT || x.abs() > EXACT - y.abs() {
            break;
        }
        if x / scale == a && y / scale == b {
            return (x + y) / scale;
        }
        scale *= 10.0;
    }
    a + b
}

impl PeerCredit {
    /// Include one quote from the list of leases still in hand.
    pub fn count_held(&mut self, quote: f64) {
        self.held_ncu = add_quotes(self.held_ncu, quote);
    }

    /// Before anyone works, check that the full quote can still be counted.
    /// Any held lease, including the cheapest one, may be the last to arrive.
    pub fn check_hold(&self, quote: f64, smallest_held: Option<f64>) -> Result<(), LedgerError> {
        let mut preview = *self;
        preview.count_delivery(quote)?;
        if let Some(smallest) = smallest_held {
            preview.count_delivery(self.held_ncu)?;
            let total = preview.delivered_ncu;
            let last = smallest.min(quote);
            if last < total.next_up() - total
                || add_quotes(total, -add_quotes(total, -last)) != last
            {
                return Err(LedgerError::InvalidParameter(
                    "a held quote would lose precision",
                ));
            }
        }
        Ok(())
    }

    /// Count a delivery after removing it from the leases still in hand.
    pub fn count_delivery(&mut self, quote: f64) -> Result<(), LedgerError> {
        let total = add_quotes(self.delivered_ncu, quote);
        if !is_positive_ncu(quote)
            || !total.is_finite()
            || add_quotes(total, -self.delivered_ncu) != quote
            || add_quotes(total, -quote) != self.delivered_ncu
        {
            return Err(LedgerError::InvalidParameter(
                "total deliveries out of range",
            ));
        }
        self.delivered_ncu = total;
        Ok(())
    }

    /// Work that has yet to be repaid. Negative if this Guild owes more.
    fn outstanding(&self) -> Result<f64, LedgerError> {
        let amounts = [
            self.delivered_ncu,
            self.held_ncu,
            self.owed_ncu,
            self.written_off_ncu,
        ];
        if amounts.iter().any(|n| !n.is_finite() || *n < 0.0)
            || self.written_off_ncu > self.delivered_ncu
        {
            return Err(LedgerError::InvalidParameter(
                "invalid account of work for a peer",
            ));
        }
        Ok(add_quotes(
            add_quotes(self.delivered_ncu, -self.written_off_ncu),
            -self.owed_ncu,
        ))
    }

    /// The highest quote to ask for, and to accept if another worker took a lease
    /// while the request was on its way.
    pub fn max_quote(&self, limit_ncu: f64) -> Result<f64, LedgerError> {
        if !limit_ncu.is_finite() || limit_ncu < 0.0 {
            return Err(LedgerError::InvalidParameter(
                "credit limit must be finite and nonnegative",
            ));
        }
        let left = add_quotes(add_quotes(limit_ncu, -self.outstanding()?), -self.held_ncu);
        if !left.is_finite() {
            return Err(LedgerError::InvalidParameter(
                "credit for the peer is out of range",
            ));
        }
        Ok(left.max(0.0))
    }

    /// Only a delivery can be forgiven. A lease might still come back unused.
    pub fn write_off(&mut self, ncu: f64) -> Result<(), LedgerError> {
        if !is_positive_ncu(ncu) || ncu > self.outstanding()? {
            return Err(LedgerError::InvalidParameter(
                "write off a positive amount no larger than the outstanding work",
            ));
        }
        let next = add_quotes(self.written_off_ncu, ncu);
        // Restoring even a little more room than the operator asked for is a loss.
        let before = add_quotes(self.delivered_ncu, -self.written_off_ncu);
        let after = add_quotes(self.delivered_ncu, -next);
        if next > self.delivered_ncu
            || add_quotes(next, -self.written_off_ncu) != ncu
            || add_quotes(before, -after) != ncu
        {
            return Err(LedgerError::InvalidParameter("write-off is out of range"));
        }
        self.written_off_ncu = next;
        Ok(())
    }
}

/// What a requester commits to when a job is accepted.
#[derive(Debug, Clone, Copy)]
pub struct EscrowTerms<'a> {
    pub job_id: &'a str,
    pub requester_id: &'a str,
    pub collateral_ncu: f64,
    pub publish_target_uri: &'a str,
    pub license: &'a str,
    pub publication_window_hours: u32,
}

/// Guild-wide credit rules.
#[derive(Debug, Clone, Copy)]
pub struct LedgerPolicy {
    half_life_days: f64,
    overdraft_limit: f64,
}

impl Default for LedgerPolicy {
    fn default() -> Self {
        Self::new(30.0, -25.0).expect("default ledger parameters are valid")
    }
}

impl LedgerPolicy {
    /// Create a policy from a positive-balance half-life and an overdraft floor.
    pub fn new(half_life_days: f64, overdraft_limit: f64) -> Result<Self, LedgerError> {
        if !half_life_days.is_finite() || half_life_days <= 0.0 {
            return Err(LedgerError::InvalidParameter(
                "half_life_days must be finite and > 0",
            ));
        }
        if !overdraft_limit.is_finite() || overdraft_limit > 0.0 {
            return Err(LedgerError::InvalidParameter(
                "overdraft_limit must be finite and <= 0",
            ));
        }
        Ok(Self {
            half_life_days,
            overdraft_limit,
        })
    }

    /// Effective balance: positive credit decays, debt does not.
    #[must_use]
    pub fn balance(&self, account: &Account, now: DateTime<Utc>) -> f64 {
        if account.ncu <= 0.0 {
            account.ncu
        } else {
            account.ncu * decay_factor(account.updated_at, now, self.half_life_days)
        }
    }

    /// Credit `ncu` for verified work.
    pub fn credit(
        &self,
        account: &mut Account,
        ncu: f64,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        if !is_positive_ncu(ncu) {
            return Err(LedgerError::InvalidParameter(
                "credited NCU must be finite and strictly positive",
            ));
        }
        let before = self.balance(account, now);
        let balance = before + ncu;
        if !balance.is_finite() || balance <= before {
            return Err(LedgerError::InvalidParameter(
                "credited balance is out of range",
            ));
        }
        account.ncu = balance;
        account.updated_at = now;
        Ok(())
    }

    /// Check that `ncu` more can be committed on top of `reserved` NCU that is
    /// already promised to running leases.
    pub fn check_funds(
        &self,
        account: &Account,
        reserved: f64,
        ncu: f64,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        if !is_positive_ncu(ncu) {
            return Err(LedgerError::InvalidParameter(
                "charged NCU must be finite and strictly positive",
            ));
        }
        let projected = self.balance(account, now) - reserved - ncu;
        if projected < self.overdraft_limit {
            return Err(LedgerError::OverdraftExceeded {
                projected,
                limit: self.overdraft_limit,
            });
        }
        Ok(())
    }

    /// Charge `ncu`, refusing to go below the overdraft limit.
    pub fn charge(
        &self,
        account: &mut Account,
        reserved: f64,
        ncu: f64,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        self.check_funds(account, reserved, ncu, now)?;
        self.apply(account, -ncu, now);
        Ok(())
    }

    /// Charge a quote that was reserved when its lease was granted.
    ///
    /// The lease was a promise to pay, so this succeeds even if decay has since
    /// pushed the balance slightly past the overdraft limit.
    pub fn charge_reserved(
        &self,
        account: &mut Account,
        quote: f64,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        if !is_positive_ncu(quote) {
            return Err(LedgerError::InvalidParameter(
                "quoted NCU must be finite and strictly positive",
            ));
        }
        self.apply(account, -quote, now);
        Ok(())
    }

    /// Lock collateral until the job's artifact is published.
    pub fn lock_escrow(
        &self,
        account: &mut Account,
        reserved: f64,
        terms: EscrowTerms<'_>,
        now: DateTime<Utc>,
    ) -> Result<OpennessEscrow, LedgerError> {
        if account.suspended {
            return Err(LedgerError::RequesterSuspended);
        }
        let available = self.balance(account, now).max(0.0);
        self.charge(account, reserved, terms.collateral_ncu, now)?;
        Ok(OpennessEscrow {
            job_id: terms.job_id.to_string(),
            requester_id: terms.requester_id.to_string(),
            locked_ncu: terms.collateral_ncu,
            decaying_ncu: terms.collateral_ncu.min(available),
            locked_at: now,
            publish_target_uri: terms.publish_target_uri.to_string(),
            license: terms.license.to_string(),
            publication_window_hours: terms.publication_window_hours,
            deadline: None,
            status: EscrowStatus::Locked,
            published_digest: None,
        })
    }

    /// Return collateral for an artifact that was published at `published_at`.
    ///
    /// Confirmation may come after the deadline as long as publication did not.
    pub fn settle_escrow(
        &self,
        account: &mut Account,
        escrow: &mut OpennessEscrow,
        published_digest: &str,
        published_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        if published_digest.trim().is_empty() {
            return Err(LedgerError::InvalidParameter(
                "published_digest must be non-empty",
            ));
        }
        require_locked(escrow)?;
        if escrow.deadline.is_some_and(|limit| published_at > limit) {
            return Err(LedgerError::PublicationTooLate(escrow.job_id.clone()));
        }
        self.refund(account, escrow, now);
        escrow.status = EscrowStatus::Settled;
        escrow.published_digest = Some(published_digest.to_string());
        Ok(())
    }

    /// Return collateral for a job that produced nothing to publish.
    pub fn release_escrow(
        &self,
        account: &mut Account,
        escrow: &mut OpennessEscrow,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        require_locked(escrow)?;
        self.refund(account, escrow, now);
        escrow.status = EscrowStatus::Released;
        Ok(())
    }

    /// Burn collateral and suspend the requester after a missed deadline.
    pub fn forfeit_escrow(
        &self,
        account: &mut Account,
        escrow: &mut OpennessEscrow,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        require_locked(escrow)?;
        if escrow.deadline.is_none_or(|limit| now <= limit) {
            return Err(LedgerError::EscrowNotExpired(escrow.job_id.clone()));
        }
        escrow.status = EscrowStatus::Forfeited;
        account.suspended = true;
        Ok(())
    }

    fn refund(&self, account: &mut Account, escrow: &OpennessEscrow, now: DateTime<Utc>) {
        let refund = escrow.refundable_ncu(now, self.half_life_days);
        self.apply(account, refund, now);
    }

    fn apply(&self, account: &mut Account, delta: f64, now: DateTime<Utc>) {
        account.ncu = self.balance(account, now) + delta;
        account.updated_at = now;
    }
}

fn require_locked(escrow: &OpennessEscrow) -> Result<(), LedgerError> {
    if escrow.status == EscrowStatus::Locked {
        Ok(())
    } else {
        Err(LedgerError::EscrowAlreadyFinalized(escrow.job_id.clone()))
    }
}

/// In-memory mutual credit ledger for one Guild.
#[derive(Debug, Clone, Default)]
pub struct MutualCreditLedger {
    policy: LedgerPolicy,
    accounts: HashMap<String, Account>,
    escrows: HashMap<String, OpennessEscrow>,
}

impl MutualCreditLedger {
    /// Create an empty ledger governed by `policy`.
    #[must_use]
    pub fn new(policy: LedgerPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    /// Return a member's current effective (time-decayed) NCU balance.
    #[must_use]
    pub fn balance_of(&self, member_id: &str, now: DateTime<Utc>) -> f64 {
        self.accounts
            .get(member_id)
            .map_or(0.0, |account| self.policy.balance(account, now))
    }

    /// Mint non-transferable NCU for verified shard execution.
    pub fn credit_verified_work(
        &mut self,
        worker_id: &str,
        ncu: f64,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        let account = account_mut(&mut self.accounts, worker_id, now);
        self.policy.credit(account, ncu, now)
    }

    /// Debit NCU from a requester for verified shards.
    pub fn charge_compute(
        &mut self,
        requester_id: &str,
        ncu: f64,
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        let account = account_mut(&mut self.accounts, requester_id, now);
        self.policy.charge(account, 0.0, ncu, now)
    }

    /// Lock collateral NCU until the job's open artifact is publicly verified.
    pub fn lock_openness_escrow(
        &mut self,
        terms: EscrowTerms<'_>,
        now: DateTime<Utc>,
    ) -> Result<&OpennessEscrow, LedgerError> {
        if self.escrows.contains_key(terms.job_id) {
            return Err(LedgerError::EscrowAlreadyExists(terms.job_id.to_string()));
        }
        let account = account_mut(&mut self.accounts, terms.requester_id, now);
        let escrow = self.policy.lock_escrow(account, 0.0, terms, now)?;
        Ok(self
            .escrows
            .entry(terms.job_id.to_string())
            .or_insert(escrow))
    }

    /// Start the publication clock once the job has closed.
    pub fn start_publication_window(
        &mut self,
        job_id: &str,
        closed_at: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        let escrow = self
            .escrows
            .get_mut(job_id)
            .ok_or_else(|| LedgerError::EscrowNotFound(job_id.to_string()))?;
        require_locked(escrow)?;
        escrow.start_publication_window(closed_at);
        Ok(())
    }

    /// Release collateral for an artifact published now. The refund is
    /// [`OpennessEscrow::refundable_ncu`], not the nominal amount locked.
    pub fn settle_openness_escrow(
        &mut self,
        job_id: &str,
        published_digest: &str,
        now: DateTime<Utc>,
    ) -> Result<&OpennessEscrow, LedgerError> {
        let policy = self.policy;
        let (account, escrow) = self.escrow_mut(job_id, now)?;
        policy.settle_escrow(account, escrow, published_digest, now, now)?;
        Ok(escrow)
    }

    /// Forfeit collateral and suspend the requester when an artifact was not
    /// published before its deadline.
    pub fn forfeit_expired_escrow(
        &mut self,
        job_id: &str,
        now: DateTime<Utc>,
    ) -> Result<&OpennessEscrow, LedgerError> {
        let policy = self.policy;
        let (account, escrow) = self.escrow_mut(job_id, now)?;
        policy.forfeit_escrow(account, escrow, now)?;
        Ok(escrow)
    }

    /// Return `true` if the requester is currently suspended from submitting new jobs.
    #[must_use]
    pub fn is_suspended(&self, requester_id: &str) -> bool {
        self.accounts
            .get(requester_id)
            .is_some_and(|account| account.suspended)
    }

    fn escrow_mut(
        &mut self,
        job_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(&mut Account, &mut OpennessEscrow), LedgerError> {
        let escrow = self
            .escrows
            .get_mut(job_id)
            .ok_or_else(|| LedgerError::EscrowNotFound(job_id.to_string()))?;
        let account = account_mut(&mut self.accounts, &escrow.requester_id, now);
        Ok((account, escrow))
    }
}

fn account_mut<'a>(
    accounts: &'a mut HashMap<String, Account>,
    member_id: &str,
    now: DateTime<Utc>,
) -> &'a mut Account {
    accounts
        .entry(member_id.to_string())
        .or_insert_with(|| Account::open(now))
}
