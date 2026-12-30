use super::*;
use crate::{
    capacity::{Answer, Audience, Browse, Challenge, Control, Notice, Reply, Selection},
    document::{Record, Signed},
    managed::Account,
};
use chrono::Utc;
use std::time::Instant;

struct RequestTime {
    wall: i64,
    instant: Instant,
}

impl RequestTime {
    fn sample() -> Self {
        Self {
            wall: Utc::now().timestamp_millis(),
            instant: Instant::now(),
        }
    }
    fn latest(&self) -> Result<i64> {
        let elapsed = i64::try_from(self.instant.elapsed().as_nanos().div_ceil(1_000_000))
            .map_err(|_| invalid())?;
        let bound = self.wall.checked_add(elapsed).ok_or_else(invalid)?;
        let wall = Utc::now().timestamp_millis();
        if wall < self.wall || bound.abs_diff(wall) > 1000 {
            return Err(invalid());
        }
        Ok(wall.max(bound))
    }
}

impl OwnerClient {
    pub fn account(&self) -> &Account {
        &self.account
    }

    async fn capacity_request(&self, request: crate::capacity::Command) -> Result<Answer> {
        if !self.account.valid() || request.caller() != &self.account {
            return Err(invalid());
        }
        self.channel
            .control(
                "capacity",
                &Control {
                    version: 1,
                    request,
                },
            )
            .await
    }

    pub async fn prepare_capacity(
        &self,
        target: &Target,
        audience: &Audience,
    ) -> Result<Challenge> {
        if !target.valid() || audience.agreement.is_some() || !audience.valid(&self.account.guild) {
            return Err(invalid());
        }
        let request = crate::capacity::Command::Prepare {
            owner: self.account.clone(),
            target: target.clone(),
            audience: audience.clone(),
        };
        let clock = RequestTime::sample();
        let Answer::Prepared { challenge } = self.capacity_request(request).await? else {
            return Err(invalid());
        };
        if challenge.issued_ms < clock.wall
            || !challenge.matches(&self.account, target, audience, clock.latest()?)
        {
            return Err(invalid());
        }
        Ok(*challenge)
    }

    pub async fn update_capacity(&self, doc: &Signed<Notice>) -> Result<bool> {
        let clock = RequestTime::sample();
        if !doc.current(clock.wall)
            || doc.body.audience.agreement.is_some() && doc.body.disclosure.is_some()
        {
            return Err(invalid());
        }
        let cmd = crate::capacity::Command::Update {
            notice: Box::new(doc.clone()),
        };
        let Answer::Recorded {
            reference,
            applied,
            observed_ms,
        } = self.capacity_request(cmd).await?
        else {
            return Err(invalid());
        };
        let now = clock.latest()?;
        if reference != doc.body.reference()
            || observed_ms < clock.wall
            || observed_ms > now
            || !doc.current(now)
        {
            return Err(invalid());
        }
        Ok(applied)
    }

    pub async fn capacity(&self, selection: Selection) -> Result<Reply> {
        let mut request = [0u8; 16];
        getrandom::fill(&mut request).map_err(ClientError::Random)?;
        let clock = RequestTime::sample();
        let query = Browse {
            issuer: self.account.guild.clone(),
            audience: Audience {
                viewer: self.account.clone(),
                agreement: None,
            },
            request: hex::encode(request),
            observed_ms: clock.wall,
            selection,
        };
        if !query.current(clock.wall) {
            return Err(invalid());
        }
        let request = crate::capacity::Command::Read {
            query: query.clone(),
        };
        let Answer::Directory { reply } = self.capacity_request(request).await? else {
            return Err(invalid());
        };
        if !reply.answers(&query, clock.latest()?) {
            return Err(invalid());
        }
        let now = clock.latest()?;
        if !query.current(now) || reply.page.rows.iter().any(|r| r.expires_ms <= now) {
            return Err(invalid());
        }
        Ok(reply)
    }
}
