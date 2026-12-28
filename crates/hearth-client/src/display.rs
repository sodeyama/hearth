use crate::{auth::sha256_hex, device::PAIR_TTL};
use hearth_core::{
    SecretKey, SigningPayload,
    names::{is_guild_domain, is_handle, is_lower_hex},
    validate_public_key, verify_signature,
};
use serde::{Deserialize, Serialize};

pub const MAX_DISPLAYS: usize = 32;
pub const MAX_SECONDS: u32 = 3600;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub version: u8,
    pub guild: String,
    pub owner: String,
    pub broker_key: String,
    pub id: String,
    pub viewer_key: String,
    pub issued: i64,
    pub expires: i64,
    pub scope: String,
    pub signature: String,
}

impl Proof {
    pub fn issue(owner: &str, pin: &str, id: String, key: &SecretKey, now: i64) -> Option<Self> {
        let (_, guild) = owner.rsplit_once('@')?;
        let mut p = Self {
            version: 1,
            owner: owner.into(),
            broker_key: pin.into(),
            guild: guild.into(),
            id,
            viewer_key: key.public_key(),
            issued: now,
            expires: now.checked_add(PAIR_TTL)?,
            scope: "one-job".into(),
            signature: String::new(),
        };
        p.signature = key.sign(&p.payload());
        p.authentic().then_some(p)
    }
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/display-request/v1")
            .field(&self.guild)
            .field(&self.owner)
            .field(&self.broker_key)
            .field(&self.id)
            .field(&self.viewer_key)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
            .field(&self.scope)
    }
    pub fn fingerprint(&self) -> String {
        sha256_hex(self.payload().as_bytes())
    }
    pub fn authentic(&self) -> bool {
        self.version == 1
            && self.scope == "one-job"
            && self.viewer_key != self.broker_key
            && is_guild_domain(&self.guild)
            && self
                .owner
                .rsplit_once('@')
                .is_some_and(|(h, g)| g == self.guild && is_handle(h))
            && validate_public_key(&self.broker_key).is_ok()
            && is_lower_hex(&self.id, 32)
            && self.issued > 0
            && (1..=PAIR_TTL).contains(&self.expires.saturating_sub(self.issued))
            && verify_signature(&self.viewer_key, &self.payload(), &self.signature).is_ok()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fields {
    Phase,
    Counts,
    Both,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Open,
    Cancelled,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub total: u32,
    pub open: u32,
    pub verified: u32,
    pub audited: u32,
    pub failed: u32,
}
impl Counts {
    pub fn valid(&self) -> bool {
        self.total > 0
            && self.audited <= self.verified
            && self
                .open
                .checked_add(self.failed)
                .and_then(|n| n.checked_add(self.verified))
                == Some(self.total)
    }
}

pub fn alias_ok(s: &str) -> bool {
    (1..=24).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub id: String,
    pub fingerprint: String,
    pub job: String,
    pub alias: String,
    pub fields: Fields,
    pub issued: i64,
    pub expires: i64,
    pub revoked: Option<i64>,
}

impl Grant {
    pub fn valid(&self) -> bool {
        is_lower_hex(&self.id, 32)
            && is_lower_hex(&self.job, 32)
            && is_lower_hex(&self.fingerprint, 64)
            && alias_ok(&self.alias)
            && self.issued > 0
            && (1..=i64::from(MAX_SECONDS)).contains(&self.expires.saturating_sub(self.issued))
            && self.revoked.is_none_or(|t| t >= self.issued)
    }
    pub fn active(&self, now: i64) -> bool {
        self.revoked.is_none() && self.issued <= now && now < self.expires
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Grant {
        proof: Box<Proof>,
        job: String,
        alias: String,
        fields: Fields,
        ttl_secs: u32,
    },
    Revoke {
        id: String,
    },
    List,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manage {
    pub version: u8,
    pub broker_key: String,
    pub action: Action,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub version: u8,
    pub owner: String,
    pub grants: Vec<Grant>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub version: u8,
    pub broker_key: String,
    pub id: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub version: u8,
    pub id: String,
    pub fingerprint: String,
    pub alias: String,
    pub fields: Fields,
    pub at: i64,
    pub at_ms: i64,
    pub expires: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<Phase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<Counts>,
}

impl Observation {
    pub fn verified(&self, p: &Proof, now: i64) -> bool {
        self.version == 1
            && self.id == p.id
            && self.fingerprint == p.fingerprint()
            && alias_ok(&self.alias)
            && self.at == self.at_ms.div_euclid(1000)
            && self.at >= p.issued
            && self.at.abs_diff(now) <= 10
            && now < self.expires
            && (1..=i64::from(MAX_SECONDS)).contains(&self.expires.saturating_sub(self.at))
            && self.phase.is_some() == (self.fields != Fields::Counts)
            && self.counts.is_some() == (self.fields != Fields::Phase)
            && self.counts.is_none_or(|c| c.valid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_time_and_field_selection_bind_a_single_projection() {
        let broker = SecretKey::from_seed([2; 32]).public_key();
        let key = SecretKey::from_seed([7; 32]);
        let p = Proof::issue(
            "github:alice@lab.example",
            &broker,
            "c".repeat(32),
            &key,
            100,
        )
        .unwrap();
        let mut response = Observation {
            version: 1,
            id: p.id.clone(),
            fingerprint: p.fingerprint(),
            alias: "trial".into(),
            fields: Fields::Phase,
            at: 101,
            at_ms: 101_500,
            expires: 103,
            phase: Some(Phase::Open),
            counts: None,
        };
        assert!(response.verified(&p, 101));
        assert!(!response.verified(&p, 103));
        response.at_ms = 100_999;
        assert!(!response.verified(&p, 101));
        response.at_ms = 101_500;
        response.counts = Some(Counts {
            total: 2,
            verified: 0,
            open: 1,
            audited: 0,
            failed: 1,
        });
        assert!(!response.verified(&p, 101));
        response.fields = Fields::Both;
        assert!(response.verified(&p, 101));
        response.counts.as_mut().unwrap().audited = 1;
        assert!(!response.verified(&p, 101));
        let mut forged = p.clone();
        forged.scope = "control-only".into();
        assert!(!forged.authentic());
        let mut forged = p.clone();
        forged.id = "f".repeat(32);
        assert!(!forged.authentic());
        assert!(!alias_ok("a\n") && !alias_ok("run(1)") && !alias_ok(&"a".repeat(25)));
    }
}
