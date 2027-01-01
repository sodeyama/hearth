use super::*;
use crate::device::{Device as Registered, Pairing};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub host: Host,
    pub control: String,
    pub id: String,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Binding {
    fn payload(&self) -> SigningPayload {
        self.host
            .fields(SigningPayload::new("hearth/managed/binding/v1"))
            .field(&self.control)
            .field(&self.id)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Statement for Binding {
    fn valid(&self) -> bool {
        self.host.valid()
            && id(&self.id)
            && period(self.issued, self.expires)
            && validate_public_key(&self.control).is_ok()
            && self.control != self.host.enforcer
            && self.control != self.host.device.execution
            && self.control != self.host.owner.guild.key
            && self.control != self.host.owner.key
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrollment {
    pub binding: String,
    pub issued: i64,
}

impl Record for Enrollment {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/enrollment/v1")
            .field(&self.binding)
            .field(self.issued.to_be_bytes())
    }
}

impl Statement for Enrollment {
    fn valid(&self) -> bool {
        digest(&self.binding) && self.issued > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub pairing: Pairing,
    pub binding: Signed<Binding>,
    pub approval: Signed<Enrollment>,
}

impl Signed<Binding> {
    pub fn matches(&self, p: &Pairing, row: &Registered, host: &Host, now: i64) -> bool {
        let b = &self.body;
        &b.host == host
            && b.valid()
            && self.authentic(&host.device.execution)
            && (b.issued..b.expires).contains(&now)
            && p.authentic()
            && p.current(row.registered_at)
            && row.registered_at <= b.issued / 1000
            && p.owner == host.owner.member
            && p.guild == host.owner.guild.domain
            && p.broker_key == host.owner.guild.key
            && p.device_key == b.control
            && p.target == host.device.target
            && p.fingerprint() == host.device.pairing
            && row.fingerprint == host.device.pairing
            && row.target == host.device.target
            && row.revoked_at.is_none()
    }
}

impl Registration {
    pub fn matches(&self, host: &Host, row: &Registered, enrolled: i64) -> bool {
        let e = &self.approval.body;
        self.binding.matches(&self.pairing, row, host, enrolled)
            && e.valid()
            && self.approval.authentic(&host.owner.key)
            && e.binding == self.binding.body.reference()
            && (self.binding.body.issued..=enrolled).contains(&e.issued)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingRequest {
    pub pairing: Pairing,
    pub binding: Signed<Binding>,
}

impl BindingRequest {
    pub fn issue(
        pairing: Pairing,
        host: &Host,
        key: &hearth_core::SecretKey,
        id: String,
        issued: i64,
    ) -> Option<Self> {
        if !pairing.authentic()
            || key.public_key() != host.device.execution
            || pairing.target != host.device.target
            || pairing.fingerprint() != host.device.pairing
            || pairing.owner != host.owner.member
            || pairing.guild != host.owner.guild.domain
            || pairing.broker_key != host.owner.guild.key
            || pairing.issued > issued / 1000
        {
            return None;
        }
        let binding = Binding {
            host: host.clone(),
            control: pairing.device_key.clone(),
            id,
            issued,
            expires: issued.checked_add(MAX_LIFETIME)?,
        };
        if !binding.valid() {
            return None;
        }
        Some(Self {
            pairing,
            binding: binding.sign(key).ok()?,
        })
    }

    pub fn review(&self, pin: &Host, row: &Registered, now: i64) -> Option<String> {
        (row.fresh(now / 1000)
            && row.stop_revision == row.closed_through
            && self.binding.matches(&self.pairing, row, pin, now))
        .then(|| self.binding.body.reference())
    }

    pub fn confirm(
        &self,
        pin: &Host,
        row: &Registered,
        expected: &str,
        owner: &hearth_core::SecretKey,
        now: i64,
    ) -> Option<Registration> {
        let binding = self.review(pin, row, now)?;
        if binding != expected || owner.public_key() != pin.owner.key {
            return None;
        }
        let approval = Enrollment {
            binding,
            issued: now,
        }
        .sign(owner)
        .ok()?;
        let registration = Registration {
            pairing: self.pairing.clone(),
            binding: self.binding.clone(),
            approval,
        };
        registration.matches(pin, row, now).then_some(registration)
    }
}
