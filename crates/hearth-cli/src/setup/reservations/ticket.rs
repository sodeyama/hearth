use super::*;
use hearth_client::managed::{Host, PoolHold};
use hearth_core::SigningPayload;
use sha2::{Digest, Sha256};

impl Holder {
    pub fn from_host(host: &Host) -> Option<Self> {
        if !host.valid() {
            return None;
        }
        let account = &host.owner;
        let p = SigningPayload::new("hearth/managed/holder/v1")
            .field(&account.guild.domain)
            .field(&account.guild.key)
            .field(&account.member)
            .field(&account.key);
        Some(Self {
            owner: Sha256::digest(p.as_bytes()).into(),
            device: hex::decode(&host.device.target.id).ok()?.try_into().ok()?,
            generation: host.device.target.generation,
            instance: hex::decode(&host.instance).ok()?.try_into().ok()?,
        })
    }
}

impl Reservation {
    pub fn commitment(&self) -> String {
        let (mode, arbiter): (&str, &[u8]) = match &self.pool.access {
            Access::Dedicated => ("dedicated", &[]),
            Access::Shared { arbiter } => ("shared", arbiter),
        };
        let p = SigningPayload::new("hearth/managed/reservation/v1")
            .field(self.pool.physical)
            .field(self.pool.enforcer)
            .field(mode)
            .field(arbiter)
            .field(self.holder.owner)
            .field(self.holder.device)
            .field(self.holder.generation.to_be_bytes())
            .field(self.holder.instance)
            .field(self.ticket)
            .field(self.epoch.to_be_bytes())
            .field(self.begins_ms.to_be_bytes())
            .field(self.ends_ms.to_be_bytes());
        hex::encode(Sha256::digest(p.as_bytes()))
    }

    pub fn matches(&self, hold: &PoolHold) -> bool {
        let host = &hold.host;
        self.pool.valid()
            && self.epoch > 0
            && self.ticket != [0; 16]
            && self.begins_ms > 0
            && self.holder.device != [0; 16]
            && self.holder.instance != [0; 16]
            && self.holder.owner != [0; 32]
            && Some(self.holder) == Holder::from_host(host)
            && hex::encode(self.pool.physical) == host.pool
            && host
                .enforcer
                .strip_prefix("ed25519:")
                .is_some_and(|k| k == hex::encode(self.pool.enforcer))
            && self.epoch == hold.epoch
            && self.begins_ms <= hold.issued
            && hold.issued < hold.expires
            && hold.expires <= self.ends_ms
            && self.commitment() == hold.reservation
    }
}
