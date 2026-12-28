use super::{Broker, BrokerError, Result, SignedRequest};
use crate::store::reports;
use chrono::{DateTime, Utc};
use hearth_client::device::{FRESH, Report, ReportReply, Target};
use rusqlite::Connection;

fn denied() -> BrokerError {
    BrokerError::Unauthorized("invalid device report".into())
}

impl Broker {
    pub(crate) fn reporting_key(&self, target: &Target) -> Result<String> {
        if self.control_key.is_none() || !target.valid() {
            return Err(denied());
        }
        self.transact(|db| reports::key(db, target)?.ok_or_else(denied))
    }

    pub(crate) fn report(
        &self,
        question: &SignedRequest,
        r: &Report,
        clock: impl FnOnce() -> DateTime<Utc>,
    ) -> Result<ReportReply> {
        if self
            .control_key
            .as_ref()
            .is_none_or(|key| key.public_key() != r.broker_key)
            || r.version != 1
            || r.sequence == 0
            || !r.target.valid()
        {
            return Err(denied());
        }
        let accept = |db: &Connection, copy: bool, now: DateTime<Utc>| {
            let seen = question.signed_at.min(now).timestamp();
            let record = reports::find(db, &r.target)?.ok_or_else(denied)?;
            let d = record.device;
            let revoked = d.revoked_at.is_some();
            if !revoked {
                if copy {
                    if record.digest.as_deref() != Some(&question.sha256)
                        || r.sequence != record.sequence
                        || r.closed_through != d.closed_through
                    {
                        return Err(denied());
                    }
                } else if seen < d.registered_at
                    || seen < d.last_seen.unwrap_or(0)
                    || now.timestamp().saturating_sub(seen) >= FRESH
                    || r.sequence <= record.sequence
                    || r.closed_through < d.closed_through
                    || r.closed_through > d.stop_revision
                    || (r.closed_through != d.closed_through
                        && !reports::issued(db, &r.target, r.closed_through)?)
                    || !reports::update(
                        db,
                        &r.target,
                        r.sequence,
                        r.closed_through,
                        seen,
                        &question.sha256,
                    )?
                {
                    return Err(denied());
                }
            }
            Ok(ReportReply {
                version: 1,
                target: r.target.clone(),
                sequence: r.sequence,
                fingerprint: d.fingerprint,
                revoked,
                stop_revision: d.stop_revision,
                challenge: None,
            })
        };
        self.once_clock(question, clock, accept)
    }
}
