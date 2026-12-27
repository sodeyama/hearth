//! Find work for a member. A peer that asks here can only get local work.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, SubsecRound, Utc};
use hearth_client::api::{Lease, LeaseRequest};
use hearth_core::ShardReceipt;
use rusqlite::Connection;
use tokio::time::{Instant, timeout_at};

use super::{Broker, BrokerError, Result, SignedRequest, check_text, conflict, invalid};
use crate::peers::{PeerBroker, PeerError, PeerWork, printable};
use crate::store::{self, borrowed, relay};

/// A worker waits a minute for an answer. Leave time for the last transaction.
const VISIT: Duration = Duration::from_secs(40);
const POLL: Duration = Duration::from_secs(50);

fn visit_end(now: Instant, end: Instant, later: usize) -> Instant {
    let count = u32::try_from(later.saturating_add(1)).unwrap_or(u32::MAX);
    now + (end - now) / count
}

enum Search {
    Done(Option<Box<Lease>>),
    Visit(Vec<String>),
    Wait,
}

impl Broker {
    /// Enable borrowing or set a lower limit. The operator's ceiling still holds.
    pub fn with_peer_limit(mut self, domain: &str, limit_ncu: f64) -> Result<Self> {
        let (peer, _) = self.peer(domain).ok_or(BrokerError::NotFound("peer"))?;
        if peer.broker.is_none() {
            return Err(invalid("no broker address for this peer"));
        }
        self.peer_credit(domain)?.max_quote(limit_ncu)?;
        let limit = peer
            .credit_limit_ncu
            .map_or(limit_ncu, |cap| cap.min(limit_ncu));
        self.peer_limits.insert(domain.to_owned(), limit);
        Ok(self)
    }

    pub(crate) async fn on_disk<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self, DateTime<Utc>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let broker = Arc::clone(self);
        tokio::task::spawn_blocking(move || work(&broker, Utc::now()))
            .await
            .map_err(std::io::Error::other)?
    }

    fn by_debt(&self, db: &Connection, now: DateTime<Utc>) -> Result<Vec<String>> {
        let mut peers = vec![];
        for (domain, &limit) in &self.peer_limits {
            let Some((peer, _)) = self.peer(domain) else {
                continue;
            };
            if !peer.closing && !Self::waiting_for_publication(db, domain, now)? {
                let credit = borrowed::credit(db, domain)?;
                if credit.max_quote(limit)? > 0.0 {
                    peers.push((credit.max_quote(0.0)?, domain.clone()));
                }
            }
        }
        peers.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(peers.into_iter().map(|(_, domain)| domain).collect())
    }

    /// Consult the same durable request record on a copy or after a restart.
    fn previous(db: &Connection, sha: &str, now: DateTime<Utc>) -> Result<Search> {
        if relay::waiting(db, sha, now)? {
            return Ok(Search::Wait);
        }
        relay::end(db, sha)?;
        store::answer(db, sha)?
            .map(|answer| Search::Done(answer.map(Box::new)))
            .ok_or_else(|| conflict("a copy of this request came first and was refused"))
    }

    fn start_search(
        &self,
        id: &str,
        request: &SignedRequest,
        offer: &LeaseRequest,
        now: DateTime<Utc>,
    ) -> Result<Search> {
        let sha = &request.sha256;
        self.once(
            request,
            now,
            |db| {
                self.sweep(db, now)?;
                let lease = self.local_lease(db, id, offer, now)?;
                if lease.is_none() {
                    let peers = self.by_debt(db, now)?;
                    let until = now + chrono::Duration::seconds(POLL.as_secs() as i64);
                    if !peers.is_empty() && relay::begin(db, id, sha, now, until)? {
                        return Ok(Search::Visit(peers));
                    }
                }
                store::set_answer(db, sha, lease.as_ref())?;
                Ok(Search::Done(lease.map(Box::new)))
            },
            |db| Self::previous(db, sha, now),
        )
    }

    /// Remember the request before going out. Retry neither a lost poll nor a refusal
    /// under a new nonce on behalf of a copy.
    pub async fn lease_for_member(
        self: &Arc<Self>,
        id: String,
        request: SignedRequest,
        offer: LeaseRequest,
    ) -> Result<Option<Lease>> {
        let ends = Instant::now() + VISIT;
        let (worker, signed, offered) = (id.clone(), request.clone(), offer.clone());
        let mut search = self
            .on_disk(move |broker, now| broker.start_search(&worker, &signed, &offered, now))
            .await?;
        let sha = request.sha256;
        let peers = loop {
            match search {
                Search::Done(lease) => return Ok(lease.map(|l| *l)),
                Search::Visit(peers) => break peers,
                Search::Wait => {
                    if Instant::now() > ends + (POLL - VISIT) {
                        return Err(conflict("still looking for a lease"));
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let copy = sha.clone();
                    search = self
                        .on_disk(move |broker, now| {
                            broker.transact(|db| Self::previous(db, &copy, now))
                        })
                        .await?;
                }
            }
        };
        let mut chosen = None;
        let mut peers = peers.into_iter();
        while let Some(domain) = peers.next() {
            let now = Instant::now();
            if now >= ends {
                break;
            }
            // Leave the other peers a share of the remaining time. An early
            // answer gives all unused time back to the next visit.
            let until = visit_end(now, ends, peers.len());
            let ask = self.ask_peer(&domain, &id, &offer, self.peer_limits[&domain], until);
            match timeout_at(until, ask).await {
                Ok(Ok(Some(work))) => {
                    chosen = Some((domain, work));
                    break;
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    tracing::warn!(peer = domain, "no lease: {}", printable(&err.to_string()))
                }
                Err(_) => tracing::warn!(peer = domain, "visit timed out"),
            }
        }
        self.on_disk(move |broker, now| {
            let (result, returning) = broker.transact(|db| {
                let waiting = relay::waiting(db, &sha, now)?;
                relay::end(db, &sha)?;
                db.execute_batch("SAVEPOINT choose")?;
                let result = if waiting {
                    broker.finish_search(db, &id, &offer, chosen.as_ref(), now)
                } else {
                    Err(conflict("the search for a lease ended"))
                };
                match &result {
                    Ok(lease) => store::set_answer(db, &sha, lease.as_ref())?,
                    Err(_) => db.execute_batch("ROLLBACK TO choose")?,
                }
                let mut returning = None;
                if let Some((peer, work)) = &chosen
                    && !matches!(&result, Ok(Some(lease)) if lease.lease_id == work.lease.lease_id)
                    && broker.decline(db, &id, peer, work, now)?
                {
                    returning = Some(peer);
                }
                Ok((result, returning))
            })?;
            if let Some(peer) = returning {
                broker.wake_sender(peer);
            }
            result
        })
        .await
    }

    /// A valid offer can lose a race with local work or a reservation. Return it
    /// without tying up credit. A reused ID could belong to somebody else's work.
    fn decline(
        &self,
        db: &Connection,
        worker: &str,
        peer: &str,
        work: &PeerWork,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let mut lease = work.lease.clone();
        let end = now + chrono::Duration::seconds(self.config.policy.max_lease_secs.into());
        lease.expires_at = lease.expires_at.min(end);
        if lease.expires_at <= now {
            return Ok(false);
        }
        db.execute_batch("SAVEPOINT decline")?;
        if !borrowed::hold(db, peer, worker, &lease)?
            || !relay::insert(db, peer, &lease, &work.signed, &[], end)?
        {
            db.execute_batch("ROLLBACK TO decline")?;
            return Ok(false);
        }
        borrowed::give_back(db, peer, &lease.lease_id)?;
        relay::enqueue(db, peer, &lease.lease_id, now)?;
        Ok(true)
    }

    fn finish_search(
        &self,
        db: &Connection,
        id: &str,
        offer: &LeaseRequest,
        chosen: Option<&(String, PeerWork)>,
        now: DateTime<Utc>,
    ) -> Result<Option<Lease>> {
        // Jobs, worker standing and room under both limits can all change during a visit.
        self.sweep(db, now)?;
        let local = self.find_local_lease(db, id, offer, now)?;
        let Some((peer, work)) = chosen else {
            return Ok(local);
        };
        if local.is_some() {
            return Ok(local);
        }
        let mut lease = work.lease.clone();
        let policy = &self.config.policy;
        let hard_end =
            now.trunc_subsecs(3) + chrono::Duration::seconds(policy.max_lease_secs.into());
        lease.expires_at = lease.expires_at.min(hard_end).trunc_subsecs(3);
        lease.max_output_bytes = lease.max_output_bytes.min(policy.max_output_bytes);
        if lease.expires_at <= now {
            return Ok(None);
        }
        self.reserve(db, peer, id, &lease, self.peer_limits[peer], now)?;
        if !relay::insert(db, peer, &lease, &work.signed, &work.answers, hard_end)? {
            return Err(conflict("the lease ID or signed job is already in use"));
        }
        Ok(Some(lease))
    }

    /// Obtain a score input from the peer first. A claimed digest must never
    /// turn into read access to a file that belongs to a different lease.
    pub async fn fetch_score_input(
        self: &Arc<Self>,
        member: String,
        id: String,
    ) -> std::result::Result<(), PeerError> {
        let (worker, lease_id) = (member.clone(), id.clone());
        let held = self
            .on_disk(move |broker, now| {
                let found = broker.transact(|db| Ok(relay::held(db, &worker, &lease_id, now)?))?;
                if let Some(digest) = found.as_ref().and_then(|copy| copy.output.as_deref())
                    && broker.outputs.path(digest).try_exists()?
                {
                    return Ok(None);
                }
                Ok(found)
            })
            .await?;
        let Some(held) = held else { return Ok(()) };
        let Some(expected) = held.lease.output_to_score.clone() else {
            return Ok(());
        };
        let peer = PeerBroker::new(self.config(), &held.peer)?;
        let bytes = peer.score_input(&id, held.lease.max_output_bytes).await?;
        self.on_disk(move |broker, now| {
            if hearth_client::auth::sha256_hex(&bytes) != expected {
                return Err(invalid("the peer sent another text to score"));
            }
            let lease = held.lease;
            let items = lease.items_start..lease.items_end;
            check_text(&lease.workload, items, &held.answers, &bytes)?;
            broker.transact(|db| {
                if relay::held(db, &member, &id, now)?.is_none() {
                    return Err(conflict("the scoring lease ended"));
                }
                Ok(store::set_lease_output(db, &id, &expected)?)
            })?;
            broker.save_output(&id, expected, &bytes)?;
            Ok(())
        })
        .await?;
        Ok(())
    }

    /// A duplicate can arrive long after the verdict. Never put it back in the queue.
    pub(super) fn accept_delivery(
        &self,
        peer: &str,
        member: &str,
        id: &str,
        receipt: &ShardReceipt,
        now: DateTime<Utc>,
    ) -> Result<()> {
        if receipt.lease_id != id || receipt.worker.canonical_id() != member {
            return Err(invalid("the receipt does not match the lease"));
        }
        let copy = self.transact(|db| {
            if borrowed::delivery(db, peer, id, false)?.as_ref() == Some(receipt) {
                return Ok(None);
            }
            let held = relay::held(db, member, id, now)?
                .ok_or_else(|| conflict("no matching lease awaiting this result"))?;
            Ok(Some(held))
        })?;
        let Some(held) = copy else { return Ok(()) };
        receipt
            .verify_signature()
            .map_err(|err| invalid(err.to_string()))?;
        let lease = held.lease;
        if held.output.as_ref() != Some(&receipt.output_sha256) {
            return Err(conflict(super::NO_OUTPUT));
        }
        if receipt.scores.len() != lease.completions_to_score.len() {
            return Err(invalid("wrong number of scores for this lease"));
        }
        let path = self.outputs.path(&receipt.output_sha256);
        if !path.try_exists()? {
            return Err(conflict(super::NO_OUTPUT));
        }
        let bytes = std::fs::read(path)?;
        if hearth_client::auth::sha256_hex(&bytes) != receipt.output_sha256 {
            return Err(invalid("the stored output differs from the receipt"));
        }
        let checked = check_text(
            &lease.workload,
            lease.items_start..lease.items_end,
            &held.answers,
            &bytes,
        )?;
        if lease.workload.verifier.is_some() && receipt.metrics != checked.metrics {
            return Err(invalid("the receipt's metrics do not match the output"));
        }
        self.transact(|db| {
            if borrowed::delivery(db, peer, id, false)?.as_ref() == Some(receipt) {
                return Ok(());
            }
            // A return, expiry or another receipt may have won during the read.
            if relay::held(db, member, id, now)?.is_none() {
                return Err(conflict("the lease is no longer in hand"));
            }
            self.deliver(db, peer, receipt, now)?;
            relay::enqueue(db, peer, id, now)?;
            Ok(())
        })
    }

    /// A copy can ask about the current end. It cannot extend the lease.
    pub async fn renew_for_member(
        self: &Arc<Self>,
        member: String,
        id: String,
        request: SignedRequest,
    ) -> std::result::Result<DateTime<Utc>, PeerError> {
        let (worker, lease_id) = (member.clone(), id.clone());
        enum Renewal {
            Here(DateTime<Utc>),
            Abroad(String),
        }
        let renewal = self
            .on_disk(move |broker, now| {
                if broker
                    .transact(|db| Ok(relay::owner(db, &worker, &lease_id)?))?
                    .is_none()
                {
                    return broker
                        .renew_lease(&worker, &lease_id, &request, now)
                        .map(Renewal::Here);
                }
                let active = |db: &Connection| {
                    relay::held(db, &worker, &lease_id, now)?
                        .ok_or_else(|| conflict("this lease is no longer active"))
                };
                broker.once(
                    &request,
                    now,
                    |db| Ok(Renewal::Abroad(active(db)?.peer)),
                    |db| Ok(Renewal::Here(active(db)?.lease.expires_at)),
                )
            })
            .await?;
        let domain = match renewal {
            Renewal::Here(end) => return Ok(end),
            Renewal::Abroad(domain) => domain,
        };
        let peer = PeerBroker::new(self.config(), &domain)?;
        let end = peer.renew(&id).await?;
        self.on_disk(move |broker, now| {
            broker.transact(|db| {
                if relay::held(db, &member, &id, now)?.is_none() {
                    return Err(conflict("this lease is no longer active"));
                }
                Ok(relay::extend(db, &domain, &id, end)?)
            })
        })
        .await
        .map_err(Into::into)
    }

    pub(crate) fn upload_for(
        &self,
        domain: &str,
        receipt: &ShardReceipt,
    ) -> Result<Option<Vec<u8>>> {
        let lease = self.transact(|db| Ok(relay::saved(db, domain, &receipt.lease_id)?))?;
        // Scores have no upload. A client may also have carried a result itself.
        let Some(lease) = lease.filter(|lease| lease.output_to_score.is_none()) else {
            return Ok(None);
        };
        let path = self.outputs.path(&receipt.output_sha256);
        if path.metadata()?.len() > lease.max_output_bytes as u64 {
            return Err(invalid("the saved output exceeds the lease limit"));
        }
        let bytes = std::fs::read(path)?;
        if bytes.len() > lease.max_output_bytes
            || hearth_client::auth::sha256_hex(&bytes) != receipt.output_sha256
        {
            return Err(invalid("the saved output changed"));
        }
        Ok(Some(bytes))
    }

    /// Send one due result or return. A verdict may finish it during any network call.
    pub async fn forward_one(
        self: &Arc<Self>,
        domain: &str,
        now: DateTime<Utc>,
    ) -> std::result::Result<bool, PeerError> {
        let peer = domain.to_string();
        let due = self
            .on_disk(move |broker, _| broker.transact(|db| Ok(relay::next(db, &peer, now)?)))
            .await?;
        let Some((id, returning)) = due else {
            return Ok(false);
        };
        if returning {
            let peer = PeerBroker::new(self.config(), domain)?;
            let answer = peer.give_back(&id).await;
            if answer.is_ok() || answer.as_ref().is_err_and(PeerError::refusal) {
                let domain = domain.to_string();
                self.on_disk(move |broker, _| broker.return_foreign_lease(&domain, &id))
                    .await?;
            }
            answer?;
        } else {
            self.submit_delivery(domain, &id).await?;
        }
        Ok(true)
    }

    pub(crate) fn mark_sent(&self, peer: &str, id: &str) -> Result<()> {
        self.transact(|db| Ok(relay::sent(db, peer, id)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unresponsive_peer_leaves_time_for_the_next_one() {
        let start = Instant::now();
        let end = start + VISIT;
        let first = visit_end(start, end, 1);
        assert_eq!(first, start + VISIT / 2);
        assert_eq!(visit_end(first, end, 0), end);
        let early = start + Duration::from_secs(1);
        assert_eq!(visit_end(early, end, 0), end);
    }
}
