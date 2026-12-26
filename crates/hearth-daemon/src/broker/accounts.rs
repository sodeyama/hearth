//! The working Guild's copy of a peer's account (RFC-0008 §6.1).

use hearth_core::{GuildAccount, SignedAccount};

use super::{Broker, BrokerError, Result, conflict, invalid};
use crate::store::received;

impl Broker {
    /// The latest signature, without the entries, and the public key that verified it.
    /// The operator may already have removed this peer or replaced the key.
    pub fn received_account(&self, domain: &str) -> Result<Option<(String, SignedAccount)>> {
        self.transact(|db| Ok(received::latest(db, domain)?))
    }

    /// Check and save a whole page or none of it. Return the new end of the account.
    pub fn follow_account(&self, domain: &str, mut page: SignedAccount) -> Result<GuildAccount> {
        let (peer, _) = self.peer(domain).ok_or(BrokerError::NotFound("peer"))?;
        if page.entries.len() > 1000 {
            return Err(invalid("more than 1000 entries on one account page"));
        }
        self.transact(|db| {
            let known = match received::latest(db, domain)? {
                Some((_, account)) => {
                    if account.creditor != self.config.domain {
                        return Err(conflict("the saved account is for another Guild"));
                    }
                    GuildAccount {
                        number: account.number,
                        total_ncu: account.total_ncu,
                        digest: account.digest,
                    }
                }
                None => GuildAccount::default(),
            };
            let (next, entries) =
                known.follow(&page, domain, &self.config.domain, &peer.public_key)?;
            // An old prefix is not covered by the digest calculation for the new part.
            for old in &page.entries[..page.entries.len() - entries.len()] {
                if !received::matches(db, domain, old)? {
                    return Err(conflict("a repeated entry differs from the one on file"));
                }
            }
            for entry in entries {
                if !received::append(db, domain, entry)? {
                    return Err(conflict("a second account entry for the same lease"));
                }
            }
            page.entries.clear();
            received::save(db, &peer.public_key, &page)?;
            Ok(next)
        })
    }
}
