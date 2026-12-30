use super::*;
use crate::managed::Account;
use hearth_core::names::is_lower_hex;
use notice::interval;

pub const PAGE_SIZE: usize = 100;
pub const PAGE_BYTES: usize = 240 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum Selection {
    Page { after: Option<String> },
    Exact { slot: String },
}

impl Selection {
    pub fn valid(&self) -> bool {
        match self {
            Self::Page { after: None } => true,
            Self::Page { after: Some(s) } | Self::Exact { slot: s } => is_lower_hex(s, 32),
        }
    }
    fn fields(&self, p: SigningPayload) -> SigningPayload {
        match self {
            Self::Page { after: None } => p.field("page").field([0]),
            Self::Page { after: Some(s) } => p.field("page").field([1]).field(s),
            Self::Exact { slot } => p.field("exact").field(slot),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Browse {
    pub issuer: Guild,
    pub audience: Audience,
    pub request: String,
    pub observed_ms: i64,
    pub selection: Selection,
}

impl Record for Browse {
    fn payload(&self) -> SigningPayload {
        let p = SigningPayload::new("hearth/capacity/browse/v1")
            .field(&self.issuer.domain)
            .field(&self.issuer.key);
        self.selection.fields(
            self.audience
                .fields(p)
                .field(&self.request)
                .field(self.observed_ms.to_be_bytes()),
        )
    }
}

impl Browse {
    pub fn current(&self, now: i64) -> bool {
        self.audience.valid(&self.issuer)
            && self.selection.valid()
            && is_lower_hex(&self.request, 32)
            && self.observed_ms > 0
            && (0..LIFETIME_MS).contains(&now.saturating_sub(self.observed_ms))
            && bounded(self)
    }
}
impl Signed<Browse> {
    pub fn forwarded(&self, now: i64) -> bool {
        self.body.current(now)
            && bounded(self)
            && self.body.audience.agreement.is_some()
            && self.authentic(&self.body.audience.viewer.guild.key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub owner: Account,
    pub slot: String,
    pub revision: u32,
    pub sequence: u32,
    pub observed_ms: i64,
    pub expires_ms: i64,
    pub disclosure: Disclosure,
}
impl Entry {
    fn fields(&self, p: SigningPayload) -> SigningPayload {
        self.disclosure.fields(
            self.owner
                .fields(p)
                .field(&self.slot)
                .field(self.revision.to_be_bytes())
                .field(self.sequence.to_be_bytes())
                .field(self.observed_ms.to_be_bytes())
                .field(self.expires_ms.to_be_bytes()),
        )
    }
    fn listed(&self, issuer: &Guild, at: i64, now: i64) -> bool {
        &self.owner.guild == issuer
            && self.owner.valid()
            && is_lower_hex(&self.slot, 32)
            && self.revision > 0
            && self.sequence > 0
            && self.disclosure.valid()
            && interval(self.observed_ms, self.expires_ms, at)
            && now < self.expires_ms
            && bounded(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seal {
    pub request: String,
    pub observed_ms: i64,
    pub contents: String,
}
impl Record for Seal {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/capacity/seal/v1")
            .field(&self.request)
            .field(self.observed_ms.to_be_bytes())
            .field(&self.contents)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub rows: Vec<Entry>,
    pub next: Option<String>,
}
impl Page {
    pub fn seal(&self, q: &Browse, at: i64) -> Option<Seal> {
        if !self.valid(q, at, at) {
            return None;
        }
        Some(Seal {
            request: q.reference(),
            observed_ms: at,
            contents: self.digest(),
        })
    }

    fn digest(&self) -> String {
        let mut p = SigningPayload::new("hearth/capacity/page/v1")
            .field((self.rows.len() as u64).to_be_bytes());
        for row in &self.rows {
            p = row.fields(p);
        }
        let p = match &self.next {
            None => p.field([0]),
            Some(n) => p.field([1]).field(n),
        };
        sha256_hex(p.as_bytes())
    }

    fn valid(&self, q: &Browse, at: i64, now: i64) -> bool {
        if self.rows.len() > PAGE_SIZE
            || at > now
            || !q.current(at)
            || !q.current(now)
            || !self.rows.iter().all(|r| r.listed(&q.issuer, at, now))
            || !serde_json::to_vec(self).is_ok_and(|b| b.len() <= PAGE_BYTES)
        {
            return false;
        }
        match &q.selection {
            Selection::Exact { slot } => {
                self.next.is_none()
                    && self.rows.len() <= 1
                    && self.rows.first().is_none_or(|r| &r.slot == slot)
            }
            Selection::Page { after } => {
                self.rows.windows(2).all(|p| p[0].slot < p[1].slot)
                    && after
                        .as_ref()
                        .is_none_or(|k| self.rows.first().is_none_or(|r| &r.slot > k))
                    && self.next.as_ref().is_none_or(|n| {
                        self.rows.len() == PAGE_SIZE
                            && self.rows.last().is_some_and(|r| &r.slot == n)
                    })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub page: Page,
    pub seal: Signed<Seal>,
}

impl Reply {
    pub fn answers(&self, q: &Browse, now: i64) -> bool {
        let b = &self.seal.body;
        self.page.valid(q, b.observed_ms, now)
            && bounded(&self.seal)
            && b.request == q.reference()
            && self.seal.authentic(&q.issuer.key)
            && b.contents == self.page.digest()
    }
}
