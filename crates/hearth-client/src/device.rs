use hearth_core::{
    SecretKey, SigningPayload,
    names::{is_guild_domain, is_handle, is_lower_hex},
    validate_public_key, verify_signature,
};
use serde::{Deserialize, Serialize};

use crate::auth::sha256_hex;

pub const PAIR_TTL: i64 = 900;
pub const FRESH: i64 = 45;
pub const MAX_DEVICES: usize = 64;
pub const REPORT_INTERVAL: u64 = 15;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub id: String,
    pub generation: u32,
}

impl Target {
    pub fn valid(&self) -> bool {
        is_lower_hex(&self.id, 32) && self.generation > 0
    }
    pub fn caller(&self) -> String {
        format!("device:{}:{}", self.id, self.generation)
    }
    pub fn from_caller(caller: &str) -> Option<Self> {
        let (id, generation) = caller.strip_prefix("device:")?.split_once(':')?;
        let target = Self {
            id: id.into(),
            generation: generation.parse().ok()?,
        };
        (target.valid() && target.caller() == caller).then_some(target)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pairing {
    pub version: u8,
    pub guild: String,
    pub owner: String,
    pub broker_key: String,
    pub target: Target,
    pub device_key: String,
    pub request_id: String,
    pub issued: i64,
    pub expires: i64,
    pub scope: String,
    pub signature: String,
}

impl Pairing {
    pub fn issue(
        owner: &str,
        broker_key: &str,
        target: Target,
        request_id: &str,
        key: &SecretKey,
        now: i64,
    ) -> Option<Self> {
        let (_, guild) = owner.rsplit_once('@')?;
        let mut item = Self {
            version: 1,
            guild: guild.into(),
            owner: owner.into(),
            broker_key: broker_key.into(),
            target,
            device_key: key.public_key(),
            request_id: request_id.into(),
            issued: now,
            expires: now.checked_add(PAIR_TTL)?,
            scope: "control-only".into(),
            signature: String::new(),
        };
        item.signature = key.sign(&item.payload());
        item.authentic().then_some(item)
    }
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/device-pair/v1")
            .field(&self.guild)
            .field(&self.owner)
            .field(&self.broker_key)
            .field(&self.target.id)
            .field(self.target.generation.to_be_bytes())
            .field(&self.device_key)
            .field(&self.request_id)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
            .field(&self.scope)
    }
    pub fn fingerprint(&self) -> String {
        sha256_hex(self.payload().as_bytes())
    }
    pub fn authentic(&self) -> bool {
        self.version == 1
            && self.scope == "control-only"
            && is_guild_domain(&self.guild)
            && self
                .owner
                .rsplit_once('@')
                .is_some_and(|(handle, domain)| domain == self.guild && is_handle(handle))
            && self.target.valid()
            && is_lower_hex(&self.request_id, 32)
            && self.device_key != self.broker_key
            && self.issued > 0
            && (1..=PAIR_TTL).contains(&self.expires.saturating_sub(self.issued))
            && validate_public_key(&self.broker_key).is_ok()
            && verify_signature(&self.device_key, &self.payload(), &self.signature).is_ok()
    }
    pub fn current(&self, now: i64) -> bool {
        self.issued <= now && now < self.expires
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerRequest {
    pub version: u8,
    pub broker_key: String,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    List,
    Confirm { pairing: Box<Pairing> },
    Revoke { target: Target },
    Stop { request_id: String, scope: Scope },
    Progress { request_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case", deny_unknown_fields)]
pub enum Scope {
    One { target: Target },
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub target: Target,
    pub fingerprint: String,
    pub registered_at: i64,
    pub revoked_at: Option<i64>,
    pub last_seen: Option<i64>,
    pub stop_revision: u32,
    pub closed_through: u32,
}

impl Device {
    pub fn fresh(&self, now: i64) -> bool {
        self.revoked_at.is_none()
            && self
                .last_seen
                .is_some_and(|at| (0..FRESH).contains(&now.saturating_sub(at)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Inventory {
        devices: Vec<Device>,
    },
    Registration {
        device: Device,
    },
    Stop {
        request_id: String,
        scope: Scope,
        revision: u32,
        targets: Vec<Device>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerReply {
    pub version: u8,
    pub observed_at_ms: i64,
    pub owner: String,
    pub data: Response,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub version: u8,
    pub broker_key: String,
    pub target: Target,
    pub sequence: u32,
    pub closed_through: u32,
    #[serde(default)]
    pub recover: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportReply {
    pub version: u8,
    pub target: Target,
    pub sequence: u32,
    pub fingerprint: String,
    pub revoked: bool,
    pub stop_revision: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_binding_is_covered_and_a_document_has_an_exclusive_expiry() {
        let key = SecretKey::from_seed([3; 32]);
        let broker = SecretKey::from_seed([2; 32]);
        let target = Target {
            id: "01".repeat(16),
            generation: 1,
        };
        let doc = Pairing::issue(
            "github:alice@home.example",
            &broker.public_key(),
            target.clone(),
            &"a".repeat(32),
            &key,
            100,
        )
        .unwrap();
        assert_eq!(Target::from_caller(&target.caller()), Some(target));
        assert!(Target::from_caller(&format!("device:{}:01", doc.target.id)).is_none());
        assert!(doc.authentic() && doc.current(100) && doc.current(999));
        assert!(!doc.current(99) && !doc.current(1000));
        let body = serde_json::to_value(&doc).unwrap();
        for (field, change) in [
            ("scope", serde_json::json!("execute")),
            ("version", 2.into()),
            ("guild", "other.example".into()),
            ("owner", "github:bob@home.example".into()),
            (
                "broker_key",
                SecretKey::from_seed([5; 32]).public_key().into(),
            ),
            (
                "device_key",
                SecretKey::from_seed([4; 32]).public_key().into(),
            ),
            (
                "target",
                serde_json::json!({"id":doc.target.id,"generation":2}),
            ),
            (
                "target",
                serde_json::json!({"id":"bc".repeat(16),"generation":1}),
            ),
            ("issued", 101.into()),
            ("expires", 999.into()),
            ("request_id", "2".repeat(32).into()),
            ("signature", String::new().into()),
        ] {
            let mut altered = body.clone();
            altered[field] = change;
            assert!(
                !serde_json::from_value::<Pairing>(altered)
                    .unwrap()
                    .authentic(),
                "{field}"
            );
        }
        let mut extra = body;
        extra["code"] = "echo".into();
        assert!(serde_json::from_value::<Pairing>(extra).is_err());
    }

    #[test]
    fn a_stale_or_revoked_report_cannot_establish_presence() {
        let mut device = Device {
            target: Target {
                id: "a".repeat(32),
                generation: 2,
            },
            fingerprint: "f".repeat(64),
            registered_at: 1,
            last_seen: None,
            revoked_at: None,
            stop_revision: 0,
            closed_through: 0,
        };
        assert!(!device.fresh(1));
        device.last_seen = Some(13);
        assert!(!device.fresh(12) && device.fresh(13) && device.fresh(57) && !device.fresh(58));
        device.revoked_at = Some(14);
        assert!(!device.fresh(14));
    }
}
