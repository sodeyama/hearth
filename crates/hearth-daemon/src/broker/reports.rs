use super::{Broker, BrokerError, Result, SignedRequest};
use crate::store::reports;
use chrono::{DateTime, Utc};
use hearth_client::device::{FRESH, Report, ReportReply, Target};
use rusqlite::Connection;

fn denied() -> BrokerError {
    BrokerError::Unauthorized("invalid device report".into())
}

fn observed(signed: DateTime<Utc>, received: DateTime<Utc>, writer: DateTime<Utc>) -> i64 {
    signed.min(received).min(writer).timestamp()
}

impl Broker {
    fn stop_payload(
        &self,
        db: &Connection,
        r: &Report,
        device: &hearth_client::device::Device,
        revision: u32,
    ) -> Result<hearth_core::SigningPayload> {
        let (owner, id) = reports::stop(db, &r.target, revision)?.ok_or_else(denied)?;
        Ok(hearth_core::SigningPayload::new("hearth/device-stop/v1")
            .field(&self.config.domain)
            .field(owner)
            .field(&r.broker_key)
            .field(&r.target.id)
            .field(r.target.generation.to_be_bytes())
            .field(&device.fingerprint)
            .field(revision.to_be_bytes())
            .field(id))
    }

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
        arrival: DateTime<Utc>,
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
            let seen = observed(question.signed_at, arrival, now);
            let record = reports::find(db, &r.target)?.ok_or_else(denied)?;
            let d = record.device;
            let revoked = d.revoked_at.is_some();
            if !revoked {
                let closed = if r.recover {
                    if d.stop_revision == 0
                        || r.challenge.is_some()
                        || r.closed_through > d.closed_through
                    {
                        return Err(denied());
                    }
                    d.closed_through
                } else {
                    r.closed_through
                };
                if copy {
                    if record.digest.as_deref() != Some(&question.sha256)
                        || r.sequence != record.sequence
                        || closed != d.closed_through
                    {
                        return Err(denied());
                    }
                } else if seen < d.registered_at
                    || seen < d.last_seen.unwrap_or(0)
                    || now.timestamp().saturating_sub(seen) >= FRESH
                    || r.sequence <= record.sequence
                    || closed < d.closed_through
                    || r.closed_through > d.stop_revision
                    || (closed != d.closed_through && {
                        let challenge = r.challenge.as_deref().ok_or_else(denied)?;
                        let payload = self.stop_payload(db, r, &d, r.closed_through)?;
                        hearth_core::verify_signature(&r.broker_key, &payload, challenge).is_err()
                    })
                    || !reports::update(db, &r.target, r.sequence, closed, seen, &question.sha256)?
                {
                    return Err(denied());
                }
            }
            let challenge = if revoked || d.stop_revision == 0 {
                None
            } else {
                let payload = self.stop_payload(db, r, &d, d.stop_revision)?;
                Some(self.control_key.as_ref().ok_or_else(denied)?.sign(&payload))
            };
            Ok(ReportReply {
                version: 1,
                target: r.target.clone(),
                sequence: r.sequence,
                fingerprint: d.fingerprint,
                revoked,
                stop_revision: d.stop_revision,
                challenge,
            })
        };
        self.once_clock(question, clock, accept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_bodies_and_late_writers_cannot_extend_presence() {
        let at = |s| DateTime::from_timestamp(s, 0).unwrap();
        assert_eq!(observed(at(130), at(100), at(105)), 100);
        assert_eq!(observed(at(98), at(100), at(105)), 98);
        assert_eq!(observed(at(101), at(100), at(96)), 96);
    }
}
