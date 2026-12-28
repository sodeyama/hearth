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
        let request = Read {
            version: 1,
            broker_key: self.proof.broker_key.clone(),
            id: self.proof.id.clone(),
        };
        let v: Observation = self.channel.control("display", &request).await?;
        if !v.verified(&self.proof, chrono::Utc::now().timestamp()) {
            return Err(invalid());
        }
        Ok(v)
    }
}
