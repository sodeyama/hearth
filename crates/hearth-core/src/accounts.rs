//! What one Guild owes another (RFC-0008 §6.1).
//!
//! The Guild that owes keeps a [`GuildAccount`] and signs it. The other one follows it,
//! so it notices if something changes that was signed before.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::models::ShardReceipt;
use crate::signing::{SecretKey, SignatureError, SigningPayload, verify_signature};

/// Why an account cannot be believed, or not be continued.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum AccountError {
    #[error("the account says what '{debtor}' owes '{creditor}'")]
    OtherGuilds { debtor: String, creditor: String },
    #[error("signature of the account: {0}")]
    Signature(#[from] SignatureError),
    /// This is an old answer that comes late, or the peer has lost its latest entries.
    /// What it signed before still counts.
    #[error("the account ends with entry {ends}, but there was an entry {known} before")]
    Behind { ends: u64, known: u64 },
    #[error("entry {expected} of the account is missing")]
    Gap { expected: u64 },
    #[error("entry {0} pays an amount that is not positive")]
    Amount(u64),
    #[error("the entries do not add up to what the account says")]
    Total,
    #[error("the account is not a continuation of what was signed before")]
    Rewritten,
}

/// What became of a lease for which a receipt arrived.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "lowercase")]
pub enum LeaseOutcome {
    Paid {
        ncu: f64,
    },
    /// Others contradict the result. Whoever follows the account has to look at the evidence
    /// themselves.
    Refuted {
        /// Receipts of those who decided, with their scores.
        scores: Vec<ShardReceipt>,
        /// Places of the completions that these scores are about.
        completions: Vec<u32>,
    },
    Unpaid {
        reason: String,
    },
}

/// One line of an account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountEntry {
    /// Counts from 1.
    pub number: u64,
    pub lease_id: String,
    #[serde(flatten)]
    pub outcome: LeaseOutcome,
}

impl AccountEntry {
    /// Digest that stands for this entry and all before it.
    fn digest(&self, previous: &str) -> String {
        let entry = SigningPayload::new("hearth/account-entry/v1")
            .field(previous)
            .field(self.number.to_be_bytes())
            .field(&self.lease_id);
        let entry = match &self.outcome {
            LeaseOutcome::Paid { ncu } => entry.field("paid").field(ncu.to_bits().to_be_bytes()),
            LeaseOutcome::Refuted {
                scores,
                completions,
            } => {
                let places: Vec<u8> = completions.iter().flat_map(|at| at.to_be_bytes()).collect();
                scores
                    .iter()
                    .fold(entry.field("refuted"), |entry, receipt| {
                        entry
                            .field(receipt.payload().as_bytes())
                            .field(&receipt.signature)
                    })
                    .field(places)
            }
            LeaseOutcome::Unpaid { reason } => entry.field("unpaid").field(reason),
        };
        hex::encode(Sha256::digest(entry.as_bytes()))
    }
}

/// `GET /v1/account`: an account and its latest entries, as the debtor sends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignedAccount {
    /// Domain of the Guild that owes.
    pub debtor: String,
    pub creditor: String,
    /// Number of the last entry, or 0.
    pub number: u64,
    pub total_ncu: f64,
    pub digest: String,
    /// In order. The last one has the number of the account.
    pub entries: Vec<AccountEntry>,
    /// Made with the key of the debtor's broker. It covers the entries by their digest.
    pub signature: String,
}

impl SignedAccount {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/account/v1")
            .field(&self.debtor)
            .field(&self.creditor)
            .field(self.number.to_be_bytes())
            .field(self.total_ncu.to_bits().to_be_bytes())
            .field(&self.digest)
    }
}

/// What a Guild has ever promised to pay another one, up to some entry.
#[derive(Debug, Clone, PartialEq)]
pub struct GuildAccount {
    pub number: u64,
    /// Never falls.
    pub total_ncu: f64,
    /// Stands for all entries so far.
    pub digest: String,
}

impl Default for GuildAccount {
    fn default() -> Self {
        Self {
            number: 0,
            total_ncu: 0.0,
            digest: "0".repeat(64),
        }
    }
}

impl GuildAccount {
    /// Add what became of a lease. A lease must not get a second entry, which only
    /// somebody who knows all of them can tell.
    pub fn add(
        &mut self,
        lease_id: &str,
        outcome: LeaseOutcome,
    ) -> Result<AccountEntry, AccountError> {
        let entry = AccountEntry {
            number: self.number + 1,
            lease_id: lease_id.to_string(),
            outcome,
        };
        *self = self.with(&entry)?;
        Ok(entry)
    }

    /// Sign the account, and send these entries along, which have to be its latest.
    #[must_use]
    pub fn sign(
        &self,
        debtor: &str,
        creditor: &str,
        entries: Vec<AccountEntry>,
        key: &SecretKey,
    ) -> SignedAccount {
        let mut account = SignedAccount {
            debtor: debtor.to_string(),
            creditor: creditor.to_string(),
            number: self.number,
            total_ncu: self.total_ncu,
            digest: self.digest.clone(),
            entries,
            signature: String::new(),
        };
        account.signature = key.sign(&account.payload());
        account
    }

    /// Follow the account of a peer from what is known of it to what it says now.
    ///
    /// Returns the entries that are new. The same answer may arrive twice, so it can begin
    /// with some that are known. An entry counts only if there is no other one for its
    /// lease, which the caller has to check.
    pub fn follow<'a>(
        &self,
        signed: &'a SignedAccount,
        debtor: &str,
        creditor: &str,
        public_key: &str,
    ) -> Result<(Self, &'a [AccountEntry]), AccountError> {
        if signed.debtor != debtor || signed.creditor != creditor {
            return Err(AccountError::OtherGuilds {
                debtor: signed.debtor.clone(),
                creditor: signed.creditor.clone(),
            });
        }
        verify_signature(public_key, &signed.payload(), &signed.signature)?;
        if signed.number < self.number {
            return Err(AccountError::Behind {
                ends: signed.number,
                known: self.number,
            });
        }
        let is_known = |entry: &AccountEntry| entry.number <= self.number;
        let known = signed
            .entries
            .iter()
            .take_while(|entry| is_known(entry))
            .count();
        let (repeated, entries) = signed.entries.split_at(known);
        // The repeated part must end at our last entry and be in order too.
        let mut expected = self.number;
        for entry in repeated.iter().rev() {
            if entry.number != expected || expected == 0 {
                return Err(AccountError::Gap {
                    expected: expected.max(1),
                });
            }
            expected -= 1;
        }
        let mut account = self.clone();
        for entry in entries {
            account = account.with(entry)?;
        }
        if account.number != signed.number {
            return Err(AccountError::Gap {
                expected: account.number + 1,
            });
        }
        if account.digest != signed.digest {
            return Err(AccountError::Rewritten);
        }
        // Both sides add the same numbers in the same order.
        if account.total_ncu != signed.total_ncu {
            return Err(AccountError::Total);
        }
        Ok((account, entries))
    }

    fn with(&self, entry: &AccountEntry) -> Result<Self, AccountError> {
        if entry.number != self.number + 1 {
            return Err(AccountError::Gap {
                expected: self.number + 1,
            });
        }
        let mut total_ncu = self.total_ncu;
        if let LeaseOutcome::Paid { ncu } = entry.outcome {
            total_ncu += ncu;
            // A total with something that is not a number is none either.
            if ncu <= 0.0 || !total_ncu.is_finite() {
                return Err(AccountError::Amount(entry.number));
            }
        }
        Ok(Self {
            number: entry.number,
            total_ncu,
            digest: entry.digest(&self.digest),
        })
    }
}
