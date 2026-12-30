use super::*;
use crate::managed::{Account, Host};
use hearth_core::names::is_lower_hex;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Challenge {
    pub host: Host,
    pub audience: Audience,
    pub generation: String,
    pub revision: u32,
    pub issued_ms: i64,
}
impl Challenge {
    pub fn matches(
        &self,
        owner: &Account,
        target: &crate::device::Target,
        audience: &Audience,
        now: i64,
    ) -> bool {
        &self.host.owner == owner
            && &self.host.device.target == target
            && self.host.valid()
            && &self.audience == audience
            && audience.valid(&owner.guild)
            && self.revision > 0
            && self.revision < u32::MAX
            && is_lower_hex(&self.generation, 32)
            && self.issued_ms > 0
            && (0..LIFETIME_MS).contains(&now.saturating_sub(self.issued_ms))
    }
}

pub const LIFETIME_MS: i64 = crate::device::FRESH * 1000;
pub const REFRESH_SECS: u64 = crate::device::REPORT_INTERVAL;

pub(super) fn interval(start: i64, end: i64, now: i64) -> bool {
    start > 0 && (start..end).contains(&now) && end - start <= LIFETIME_MS
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audience {
    pub viewer: Account,
    pub agreement: Option<String>,
}
impl Audience {
    pub fn valid(&self, issuer: &Guild) -> bool {
        let to = &self.viewer.guild;
        issuer.valid()
            && self.viewer.valid()
            && self.viewer.key != issuer.key
            && match &self.agreement {
                Some(s) => {
                    issuer.domain != to.domain && issuer.key != to.key && is_lower_hex(s, 64)
                }
                None => issuer == to,
            }
    }

    pub(super) fn fields(&self, p: SigningPayload) -> SigningPayload {
        let p = self.viewer.fields(p);
        match &self.agreement {
            None => p.field([0]),
            Some(s) => p.field([1]).field(s),
        }
    }
    pub fn reference(&self) -> String {
        sha256_hex(
            self.fields(SigningPayload::new("hearth/capacity/audience/v1"))
                .as_bytes(),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disclosure {
    pub label: String,
    pub runtime: String,
    pub memory_gib: Option<u32>,
    pub free: bool,
}

impl Disclosure {
    pub fn valid(&self) -> bool {
        !self.label.is_empty() && self.label.len()<=32 && self.label==self.label.trim()
            && self.label.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c,' '|'_'|'-') ||
                matches!(c,'\u{3041}'..='\u{3096}'|'\u{30A1}'..='\u{30FA}'|'ー'|'\u{4E00}'..='\u{9FFF}'))
            && crate::managed::runtime(&self.runtime) && self.memory_gib!=Some(0)
    }
    pub(super) fn fields(&self, p: SigningPayload) -> SigningPayload {
        let p = p.field(&self.label).field(&self.runtime);
        let p = match self.memory_gib {
            Some(value) => p.field([1]).field(value.to_be_bytes()),
            None => p.field([0]),
        };
        p.field([u8::from(self.free)])
    }
    pub fn same_permission(&self, previous: &Self) -> bool {
        self.label == previous.label
            && self.runtime == previous.runtime
            && self.memory_gib == previous.memory_gib
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    pub host: Host,
    pub audience: Audience,
    pub generation: String,
    pub revision: u32,
    pub sequence: u32,
    pub observed_ms: i64,
    pub expires_ms: i64,
    pub disclosure: Option<Disclosure>,
}

impl Record for Notice {
    fn payload(&self) -> SigningPayload {
        let p = self
            .host
            .fields(SigningPayload::new("hearth/capacity/notice/v1"));
        let p = self
            .audience
            .fields(p)
            .field(&self.generation)
            .field(self.revision.to_be_bytes())
            .field(self.sequence.to_be_bytes())
            .field(self.observed_ms.to_be_bytes())
            .field(self.expires_ms.to_be_bytes());
        match &self.disclosure {
            None => p.field([0]),
            Some(d) => d.fields(p.field([1])),
        }
    }
}

impl Signed<Notice> {
    pub fn current(&self, now: i64) -> bool {
        let n = &self.body;
        let owner = &n.host.owner;
        bounded(self)
            && n.host.valid()
            && n.audience.valid(&owner.guild)
            && n.revision > 0
            && n.sequence > 0
            && (n.disclosure.is_none() || (n.revision < u32::MAX && n.sequence < u32::MAX))
            && is_lower_hex(&n.generation, 32)
            && interval(n.observed_ms, n.expires_ms, now)
            && n.disclosure.as_ref().is_none_or(Disclosure::valid)
            && self.authentic(&owner.key)
    }
}
