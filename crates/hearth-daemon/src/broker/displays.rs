use super::{Broker, BrokerError, Result, SignedRequest, require_member};
use crate::store::{self, devices, displays};
use chrono::{DateTime, Utc};
use hearth_client::display::{
    Action, Counts, Fields, Grant, MAX_DISPLAYS, Manage, Observation, Phase, Read, Receipt,
};
use hearth_core::names::is_lower_hex;
use rusqlite::Connection;

fn denied() -> BrokerError {
    BrokerError::Unauthorized("display unavailable".into())
}

impl Broker {
    pub fn manage_display(
        &self,
        owner: &str,
        request: &SignedRequest,
        body: &Manage,
        now: DateTime<Utc>,
    ) -> Result<Receipt> {
        self.manage_display_clock(owner, request, body, || now)
    }

    pub(crate) fn manage_display_clock(
        &self,
        owner: &str,
        request: &SignedRequest,
        body: &Manage,
        clock: impl FnOnce() -> DateTime<Utc>,
    ) -> Result<Receipt> {
        if body.version != 1
            || self
                .control_key
                .as_ref()
                .is_none_or(|k| k.public_key() != body.broker_key)
        {
            return Err(denied());
        }
        let execute = |db: &Connection, copy: bool, now: DateTime<Utc>| {
            let member = require_member(db, owner)?;
            let at = now.timestamp();
            let grants = match &body.action {
                Action::List => displays::active(db, owner, at)?,
                Action::Grant {
                    proof,
                    job,
                    alias,
                    fields,
                    ttl_secs,
                } => {
                    if owner != proof.owner
                        || self.config.domain != proof.guild
                        || proof.broker_key != body.broker_key
                        || !proof.authentic()
                        || self
                            .config
                            .peers
                            .iter()
                            .any(|p| p.public_key == proof.viewer_key)
                    {
                        return Err(denied());
                    }
                    let candidate = Grant {
                        id: proof.id.clone(),
                        fingerprint: proof.fingerprint(),
                        job: job.clone(),
                        alias: alias.clone(),
                        fields: *fields,
                        issued: at,
                        expires: at.checked_add(i64::from(*ttl_secs)).ok_or_else(denied)?,
                        revoked: None,
                    };
                    if !candidate.valid() {
                        return Err(denied());
                    }
                    if let Some(prior) = displays::get(db, owner, &proof.id)? {
                        if prior.fingerprint != candidate.fingerprint
                            || prior.job != *job
                            || prior.alias != *alias
                            || prior.fields != *fields
                            || prior.expires.checked_sub(prior.issued) != Some(i64::from(*ttl_secs))
                        {
                            return Err(denied());
                        }
                        vec![prior]
                    } else {
                        if copy
                            || member.account.suspended
                            || proof.issued > at
                            || proof.expires <= at
                            || store::job(db, job)?.is_none_or(|j| j.requester_id != owner)
                            || devices::taken(db, &proof.viewer_key)?
                            || displays::reserved(db, owner, at)? as usize >= MAX_DISPLAYS
                            || !displays::insert(db, proof, &candidate)?
                        {
                            return Err(denied());
                        }
                        vec![candidate]
                    }
                }
                Action::Revoke { id } => {
                    let prior = displays::get(db, owner, id)?.ok_or_else(denied)?;
                    if prior.revoked.is_none() && (copy || !displays::revoke(db, owner, id, at)?) {
                        return Err(denied());
                    }
                    vec![displays::get(db, owner, id)?.ok_or_else(denied)?]
                }
            };
            Ok(Receipt {
                version: 1,
                owner: owner.into(),
                grants,
            })
        };
        self.once_clock(request, clock, execute)
    }

    pub fn viewer_key(&self, id: &str) -> Result<String> {
        if self.control_key.is_none() || !is_lower_hex(id, 32) {
            return Err(denied());
        }
        self.transact(|db| displays::key(db, id)?.ok_or_else(denied))
    }

    pub fn read_display(
        &self,
        signed: &SignedRequest,
        r: &Read,
        now: DateTime<Utc>,
    ) -> Result<Observation> {
        self.read_display_clock(signed, r, || now)
    }

    pub(crate) fn read_display_clock(
        &self,
        signed: &SignedRequest,
        r: &Read,
        clock: impl FnOnce() -> DateTime<Utc>,
    ) -> Result<Observation> {
        if r.version != 1
            || !is_lower_hex(&r.id, 32)
            || self
                .control_key
                .as_ref()
                .is_none_or(|k| k.public_key() != r.broker_key)
        {
            return Err(denied());
        }
        self.transact(|db| {
            let observed = clock();
            let at = observed.timestamp();
            let owner = displays::owner(db, &r.id)?.ok_or_else(denied)?;
            let grant = displays::get(db, &owner, &r.id)?.ok_or_else(denied)?;
            if !grant.valid()
                || !grant.active(at)
                || signed.signed_at.timestamp().abs_diff(at) > 10
                || signed.signed_at.timestamp() < grant.issued
                || require_member(db, &owner)?.account.suspended
            {
                return Err(denied());
            }
            let job = store::job(db, &grant.job)?
                .filter(|j| j.requester_id == owner)
                .ok_or_else(denied)?;
            let phase = (grant.fields != Fields::Counts).then_some(if job.cancelled {
                Phase::Cancelled
            } else if job.closed_at.is_some() {
                Phase::Closed
            } else {
                Phase::Open
            });
            let counts = if grant.fields == Fields::Phase {
                None
            } else {
                let n = store::shard_counts(db, &grant.job)?;
                Some(Counts {
                    open: n.open,
                    total: n.total,
                    verified: n.verified,
                    audited: n.audited,
                    failed: n.failed,
                })
            };
            Ok(Observation {
                version: 1,
                id: r.id.clone(),
                fingerprint: grant.fingerprint,
                alias: grant.alias,
                fields: grant.fields,
                at,
                at_ms: observed.timestamp_millis(),
                expires: grant.expires,
                phase,
                counts,
            })
        })
    }
}
