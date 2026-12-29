use super::*;
use crate::broker::{
    admission::{after_observation, observe},
    introductions::confirmed,
};
use hearth_client::{
    capacity::{Agreement, Browse, Notice, Reply},
    document::Signed,
    introduction::Guild,
};

struct Both<'a> {
    source: &'a Connection,
    destination: &'a Connection,
    at: &'a Stamp,
    end_ms: i64,
}

impl Broker {
    fn directory_issuer(&self) -> Result<Guild> {
        Ok(Guild {
            domain: self.config.domain.clone(),
            key: self.control_key.as_ref().ok_or_else(denied)?.public_key(),
        })
    }

    fn both<T>(
        &self,
        other: &Broker,
        id: &str,
        agreement: &Agreement,
        a: &Audience,
        action: impl FnOnce(Both<'_>) -> Result<T>,
    ) -> Result<T> {
        let local = self.directory_issuer()?;
        let remote = other.directory_issuer()?;
        if local.domain == remote.domain
            || local.key == remote.key
            || !a.valid(&local)
            || a.viewer.guild != remote
            || a.agreement.as_ref() != Some(&agreement.reference())
        {
            return Err(denied());
        }

        let apply = |source: &Connection, destination: &Connection| -> Result<Result<T>> {
            let now = Utc::now();
            let t = self.directory_time(now.timestamp_millis())?;
            let reader = other.directory_time(t.now)?;
            self.check_operator(source, &local)?;
            other.check_operator(destination, &remote)?;
            let seconds = now.timestamp();
            let issuer_current = observe(source, seconds)?;
            let reader_current = observe(destination, seconds)?;
            if !issuer_current || !reader_current {
                return Ok(Err(denied()));
            }
            after_observation(source, || {
                after_observation(destination, || {
                    let here = confirmed(source, id, &remote, seconds)?;
                    let there = confirmed(destination, id, &local, seconds)?;
                    let end_ms = agreement.expires_ms().ok_or_else(denied)?;
                    if !agreement.permits(&here, &local, &remote, seconds)
                        || !agreement.permits(&there, &remote, &local, seconds)
                        || end_ms <= t.now
                    {
                        return Err(denied());
                    }
                    let value = action(Both {
                        source,
                        destination,
                        at: &t,
                        end_ms,
                    })?;
                    let exit = self.directory_time(Utc::now().timestamp_millis())?;
                    let delivered = other.directory_time(exit.now)?;
                    if exit.session != t.session
                        || delivered.session != reader.session
                        || exit.now >= end_ms
                    {
                        return Err(denied());
                    }
                    Ok(value)
                })?
            })
        };
        if local.domain < remote.domain {
            self.transact(|s| other.transact(|d| apply(s, d)))?
        } else {
            other.transact(|d| self.transact(|s| apply(s, d)))?
        }
    }

    pub fn partner_challenge(
        &self,
        other: &Broker,
        id: &str,
        agreement: &Agreement,
        owner: &Account,
        target: &Target,
        audience: &Audience,
    ) -> Result<Challenge> {
        self.both(other, id, agreement, audience, |b| {
            self.challenge(b.source, owner, target, audience, b.at)
        })
    }

    pub fn partner_notice(
        &self,
        other: &Broker,
        id: &str,
        agreement: &Agreement,
        doc: &Signed<Notice>,
    ) -> Result<bool> {
        self.both(other, id, agreement, &doc.body.audience, |b| {
            if doc.body.expires_ms > b.end_ms {
                return Err(denied());
            }
            self.update(b.source, doc, b.at)
        })
    }

    pub fn partner_capacity(
        &self,
        other: &Broker,
        id: &str,
        agreement: &Agreement,
        request: &Signed<Browse>,
    ) -> Result<Reply> {
        let q = &request.body;
        let user = &q.audience.viewer;
        if !request.authentic(&user.key) {
            return Err(denied());
        }
        let reply = self.both(other, id, agreement, &q.audience, |b| {
            other.provisioned(b.destination, user)?;
            if !q.current(b.at.now) || q.issuer != self.directory_issuer()? {
                return Err(denied());
            }
            view::limit(b.destination, user, b.at)?;
            b.destination.execute(
                "DELETE FROM capacity_queries WHERE issued_ms<=?1",
                [b.at.now - LIFETIME_MS - 1000],
            )?;
            let who = Audience {
                viewer: user.clone(),
                agreement: None,
            }
            .reference();
            if b.destination.execute(
                "INSERT OR IGNORE INTO capacity_queries(viewer,request,issued_ms) VALUES(?1,?2,?3)",
                params![who, q.request, q.observed_ms],
            )? != 1
            {
                return Err(denied());
            }
            let signed = q
                .clone()
                .sign(other.control_key.as_ref().ok_or_else(denied)?)
                .map_err(|_| denied())?;
            if !signed.forwarded(b.at.now) || signed.body != *q {
                return Err(denied());
            }
            let answer = self.issue_capacity(b.source, &signed.body, b.at, b.end_ms)?;
            if !answer.answers(q, Utc::now().timestamp_millis()) {
                return Err(denied());
            }
            Ok(answer)
        })?;
        let received = Utc::now().timestamp_millis();
        if agreement.expires_ms().is_none_or(|end| end <= received) || !reply.answers(q, received) {
            return Err(denied());
        }
        Ok(reply)
    }
}
