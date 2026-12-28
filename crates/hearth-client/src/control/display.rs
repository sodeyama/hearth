use super::{OwnerClient, invalid, transport};
use crate::{
    PeerClient,
    connection::Result,
    display::{self, Action, Grant, Manage, Observation, Proof, Read, Receipt},
};
use hearth_core::{SecretKey, names::is_lower_hex};

impl OwnerClient {
    pub async fn displays(&self, action: Action) -> Result<Vec<Grant>> {
        match &action {
            Action::Grant {
                proof,
                job,
                alias,
                ttl_secs,
                ..
            } => {
                if proof.owner != self.owner
                    || proof.broker_key != self.pin
                    || !proof.authentic()
                    || !is_lower_hex(job, 32)
                    || !display::alias_ok(alias)
                    || !(1..=display::MAX_SECONDS).contains(ttl_secs)
                {
                    return Err(invalid());
                }
            }
            Action::Revoke { id } if !is_lower_hex(id, 32) => return Err(invalid()),
            _ => (),
        }
        let request = Manage {
            version: 1,
            broker_key: self.pin.clone(),
            action,
        };
        let receipt: Receipt = self.channel.control("display-owner", &request).await?;
        let grants = receipt.grants;
        if receipt.version != 1
            || receipt.owner != self.owner
            || grants.len() > display::MAX_DISPLAYS
            || !grants.iter().all(Grant::valid)
            || grants.windows(2).any(|w| w[0].id >= w[1].id)
        {
            return Err(invalid());
        }
        let valid = match (&request.action, grants.as_slice()) {
            (Action::List, rows) => rows.iter().all(|g| g.revoked.is_none()),
            (Action::Revoke { id }, [g]) => g.id == *id && g.revoked.is_some(),
            (
                Action::Grant {
                    proof,
                    job,
                    alias,
                    fields,
                    ttl_secs,
                },
                [g],
            ) => {
                g.id == proof.id
                    && g.fingerprint == proof.fingerprint()
                    && g.job == *job
                    && g.alias == *alias
                    && g.fields == *fields
                    && g.expires - g.issued == i64::from(*ttl_secs)
                    && proof.issued <= g.issued
                    && g.issued < proof.expires
            }
            _ => false,
        };
        if !valid {
            return Err(invalid());
        }
        Ok(grants)
    }
}

pub struct LiveDisplay {
    v: Observation,
    clock: super::ControllerClock,
}

impl LiveDisplay {
    pub fn current(&self) -> Option<(&Observation, i64)> {
        self.at(chrono::Utc::now().timestamp(), self.clock.elapsed())
    }

    fn at(&self, local: i64, elapsed: std::time::Duration) -> Option<(&Observation, i64)> {
        let now = local.max(self.clock.at(elapsed));
        let keep = self.v.at.abs_diff(local) <= 10
            && now < self.v.expires
            && elapsed < std::time::Duration::from_secs(6);
        keep.then_some((&self.v, now))
    }

    pub fn finish(self) -> Result<Observation> {
        if self.current().is_none() {
            return Err(invalid());
        }
        Ok(self.v)
    }
}

pub struct Viewer {
    channel: PeerClient,
    proof: Proof,
}

impl Viewer {
    pub fn new(base: &str, proof: Proof, key: SecretKey) -> Result<Self> {
        if !proof.authentic() || proof.viewer_key != key.public_key() {
            return Err(invalid());
        }
        let channel = transport(
            base,
            &proof.guild,
            &proof.broker_key,
            &format!("display:{}", proof.id),
            key,
        )?;
        Ok(Self { channel, proof })
    }
    pub async fn read(&self) -> Result<Observation> {
        self.read_live().await?.finish()
    }

    pub async fn read_live(&self) -> Result<LiveDisplay> {
        let started = std::time::Instant::now();
        let request = Read {
            version: 1,
            broker_key: self.proof.broker_key.clone(),
            id: self.proof.id.clone(),
        };
        let v: Observation = self.channel.control("display", &request).await?;
        if !v.verified(&self.proof, chrono::Utc::now().timestamp()) {
            return Err(invalid());
        }
        let clock = super::ControllerClock::new(v.at_ms, started);
        let view = LiveDisplay { v, clock };
        if view.current().is_none() {
            return Err(invalid());
        }
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use display::{Fields, Phase};
    use std::time::{Duration, Instant};
    #[test]
    fn observations_expire_in_transit_and_while_the_terminal_waits() {
        let v = Observation {
            version: 1,
            id: "d".repeat(32),
            fingerprint: "f".repeat(64),
            alias: "trial".into(),
            fields: Fields::Phase,
            at: 10,
            at_ms: 10_800,
            expires: 11,
            phase: Some(Phase::Open),
            counts: None,
        };
        let mut view = LiveDisplay {
            clock: super::super::ControllerClock::new(v.at_ms, Instant::now()),
            v,
        };
        assert_eq!(view.at(5, Duration::from_millis(198)).unwrap().1, 10);
        assert!(view.at(5, Duration::from_millis(200)).is_none());
        assert!(view.at(11, Duration::ZERO).is_none());
        view.v.expires = 50;
        assert!(view.at(12, Duration::from_secs(5)).is_some());
        assert!(view.at(12, Duration::from_secs(6)).is_none());
    }
}
