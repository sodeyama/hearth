//! The working Guild's copy of a peer's account (RFC-0008 §6.1).

use std::io::{self, Write};

use chrono::{DateTime, Utc};
use hearth_core::{AccountEntry, GuildAccount, LeaseOutcome, SignedAccount};

use rusqlite::{Connection, OpenFlags};

use super::{Broker, BrokerError, Result, conflict, invalid, require_member};
use crate::config::GuildConfig;
use crate::store::{self, borrowed, received};

impl Broker {
    /// Stream the saved proof as JSON Lines. It needs neither broker key nor
    /// write access. Saved entries never change, even during another visit.
    pub fn export_account(config: &GuildConfig, domain: &str, mut out: impl Write) -> Result<()> {
        let db = Connection::open_with_flags(
            config.data_dir.join("guild.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let (key, account) =
            received::latest(&db, domain)?.ok_or(BrokerError::NotFound("saved account"))?;
        let header = serde_json::json!({"public_key": key, "account": account});
        writeln!(out, "{header}")?;
        for number in 1..=account.number {
            let entry = received::entry(&db, domain, number)?
                .ok_or(BrokerError::NotFound("account entry"))?;
            let json = serde_json::to_string(&entry).map_err(io::Error::other)?;
            // JSON escapes line breaks and ESC. Escape other controls from the peer
            // as well, without changing the value a reader will verify.
            for unit in json.encode_utf16() {
                match unit {
                    32..=126 => out.write_all(&[unit as u8])?,
                    _ => write!(out, "\\u{unit:04x}")?,
                }
            }
            writeln!(out)?;
        }
        out.flush()?;
        Ok(())
    }

    /// The latest signature, without the entries, and the public key that verified it.
    /// The operator may already have removed this peer or replaced the key.
    pub fn received_account(&self, domain: &str) -> Result<Option<(String, SignedAccount)>> {
        self.transact(|db| Ok(received::latest(db, domain)?))
    }

    /// Saved entries never change. A reader can walk to a saved number one at a
    /// time, even while the broker adds more.
    pub fn received_entry(&self, domain: &str, number: u64) -> Result<AccountEntry> {
        self.transact(|db| {
            received::entry(db, domain, number)?.ok_or(BrokerError::NotFound("account entry"))
        })
    }

    /// Check and save a whole page or none of it. Return the new end of the account.
    pub fn follow_account(
        &self,
        domain: &str,
        mut page: SignedAccount,
        now: DateTime<Utc>,
    ) -> Result<GuildAccount> {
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
                if let Some((id, quote)) = borrowed::decide(db, domain, entry)?
                    && matches!(entry.outcome, LeaseOutcome::Paid { .. })
                {
                    let mut member = require_member(db, &id)?;
                    let at = now.max(member.account.updated_at);
                    self.ledger.credit(&mut member.account, quote, at)?;
                    store::save_member(db, &member)?;
                }
            }
            page.entries.clear();
            received::save(db, &peer.public_key, &page)?;
            Ok(next)
        })
    }
}
