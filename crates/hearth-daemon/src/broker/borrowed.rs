//! Count what a member does for a peer, even if that peer never answers.

use chrono::{DateTime, Utc};
use hearth_client::api::Lease;
use hearth_core::{PeerCredit, ShardReceipt, names::is_lower_hex};
use rusqlite::Connection;

use super::{Broker, BrokerError, Result, conflict, invalid, require_member};
use crate::store::{self, borrowed};

impl Broker {
    /// The local figures for a peer. Its signed total is deliberately absent.
    pub fn peer_credit(&self, domain: &str) -> Result<PeerCredit> {
        self.peer(domain).ok_or(BrokerError::NotFound("peer"))?;
        self.transact(|db| Ok(borrowed::credit(db, domain)?))
    }

    /// Forgive outstanding work at home. Neither signed account changes.
    pub fn write_off(&self, domain: &str, ncu: f64) -> Result<PeerCredit> {
        self.peer(domain).ok_or(BrokerError::NotFound("peer"))?;
        self.transact(|db| {
            let mut credit = borrowed::credit(db, domain)?;
            credit.write_off(ncu)?;
            borrowed::save_credit(db, domain, &credit)?;
            Ok(credit)
        })
    }

    /// Reserve the quote of a lease checked against its manifest (RFC-0008 §4.2).
    /// For callers that carry a lease themselves. They share the worker's
    /// slots and IDs with the broker. A configured limit still applies.
    /// These callers keep the signed manifest and check publication themselves.
    pub fn hold_foreign_lease(
        &self,
        domain: &str,
        member_id: &str,
        lease: &Lease,
        limit_ncu: f64,
    ) -> Result<()> {
        self.transact(|db| {
            if store::active_leases_of(db, member_id)? >= self.config.policy.max_leases_per_worker {
                return Err(conflict("too many active leases"));
            }
            self.reserve(db, domain, member_id, lease, limit_ncu, Utc::now())
        })
    }

    pub(super) fn waiting_for_publication(
        db: &Connection,
        domain: &str,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        Ok(store::publications::blocks_work(
            db,
            domain,
            now,
            now - super::peer_publications::TO_CLOSE,
        )?)
    }

    pub(crate) fn room_for_work(&self, domain: &str, limit_ncu: f64) -> Result<f64> {
        self.transact(|db| {
            if Self::waiting_for_publication(db, domain, Utc::now())? {
                return Ok(0.0);
            }
            self.max_peer_quote(domain, &borrowed::credit(db, domain)?, limit_ncu)
        })
    }

    fn max_peer_quote(&self, domain: &str, credit: &PeerCredit, limit_ncu: f64) -> Result<f64> {
        let room = credit.max_quote(limit_ncu)?;
        match self.peer_limits.get(domain) {
            Some(&limit) => Ok(room.min(credit.max_quote(limit)?)),
            None => Ok(room),
        }
    }

    pub(super) fn reserve(
        &self,
        db: &Connection,
        domain: &str,
        member_id: &str,
        lease: &Lease,
        limit_ncu: f64,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let (peer, _) = self.peer(domain).ok_or(BrokerError::NotFound("peer"))?;
        if peer.closing {
            return Err(conflict("the peering is closing"));
        }
        if !peer.primitives.contains(&lease.workload.primitive) {
            return Err(conflict("this peering does not allow the primitive"));
        }
        if Self::waiting_for_publication(db, domain, now)? {
            return Err(conflict("waiting for this peer's publications"));
        }
        if !is_lower_hex(&lease.lease_id, 32) {
            return Err(invalid("the lease ID is malformed"));
        }
        if !lease.quoted_ncu.is_finite() || lease.quoted_ncu <= 0.0 {
            return Err(invalid("the lease needs a positive, finite quote"));
        }
        require_member(db, member_id)?;
        let credit = borrowed::credit(db, domain)?;
        if lease.quoted_ncu > self.max_peer_quote(domain, &credit, limit_ncu)? {
            return Err(conflict("the quote exceeds the limit for this peer"));
        }
        credit.check_hold(lease.quoted_ncu, borrowed::smallest_held(db, domain)?)?;
        if !borrowed::hold(db, domain, member_id, lease)? {
            return Err(conflict("the lease ID is already in use"));
        }
        Ok(())
    }

    /// A lease that lapsed or went back unused. Never undo a delivery.
    pub fn return_foreign_lease(&self, domain: &str, lease_id: &str) -> Result<()> {
        self.transact(|db| {
            if !borrowed::give_back(db, domain, lease_id)? {
                return Err(conflict("no undelivered lease to return"));
            }
            Ok(())
        })
    }

    pub(crate) fn pending_delivery(&self, domain: &str, lease: &str) -> Result<ShardReceipt> {
        self.transact(|db| {
            borrowed::delivery(db, domain, lease, true)?
                .ok_or(BrokerError::NotFound("pending delivery"))
        })
    }

    pub(crate) fn refused_delivery(&self, domain: &str, lease: &str) -> Result<()> {
        self.transact(|db| Ok(borrowed::refused(db, domain, lease)?))
    }

    /// Record a checked result before sending it. The signature must be the member's.
    pub fn record_delivery(
        &self,
        domain: &str,
        receipt: &ShardReceipt,
        now: DateTime<Utc>,
    ) -> Result<()> {
        self.peer(domain).ok_or(BrokerError::NotFound("peer"))?;
        receipt
            .verify_signature()
            .map_err(|e| invalid(e.to_string()))?;
        let id = &receipt.lease_id;
        let member = receipt.worker.canonical_id();
        if let Some(peer) = self.transact(|db| Ok(crate::store::relay::owner(db, &member, id)?))?
            && peer == domain
        {
            return self.accept_delivery(domain, &member, id, receipt, now);
        }
        self.transact(|db| self.deliver(db, domain, receipt, now))
    }

    pub(super) fn deliver(
        &self,
        db: &Connection,
        domain: &str,
        receipt: &ShardReceipt,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let member = require_member(db, &receipt.worker.canonical_id())?;
        if member.identity != receipt.worker {
            return Err(invalid("the member did not sign this receipt"));
        }
        let Some(quote) = borrowed::deliver(db, domain, receipt, now)? else {
            if borrowed::delivery(db, domain, &receipt.lease_id, false)?.as_ref() == Some(receipt) {
                return Ok(());
            }
            return Err(conflict("no matching lease awaiting this result"));
        };
        let mut credit = borrowed::credit(db, domain)?;
        credit.count_delivery(quote)?;
        Ok(borrowed::save_credit(db, domain, &credit)?)
    }
}
