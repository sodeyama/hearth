use crate::{
    auth::sha256_hex,
    document::{Record, Signed},
    introduction::Guild,
    invitation::{Phase, Side, Transcript},
};
use hearth_core::SigningPayload;
use serde::{Deserialize, Serialize};

mod control;
pub use control::{Answer, Command, Control};
mod notice;
pub use notice::Challenge;
mod view;
pub use notice::{Audience, Disclosure, LIFETIME_MS, Notice, REFRESH_SECS};
pub use view::{Browse, Entry, PAGE_BYTES, PAGE_SIZE, Page, Reply, Seal, Selection};

#[cfg(test)]
mod tests;

pub const PROTOCOL: &str = "capacity/1";
pub const RECORD_LIMIT: usize = 8192;

fn bounded(doc: &impl Serialize) -> bool {
    serde_json::to_vec(doc).is_ok_and(|b| b.len() <= RECORD_LIMIT)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    pub invitation: String,
    pub initiator: String,
    pub recipient: String,
    pub issuer: Guild,
    pub protocol: String,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Access {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/capacity/access/v1")
            .field(&self.invitation)
            .field(&self.initiator)
            .field(&self.recipient)
            .field(&self.issuer.domain)
            .field(&self.issuer.key)
            .field(&self.protocol)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Access {
    pub fn proposal(doc: &Transcript, issuer: &Guild, issued: i64, expires: i64) -> Option<Self> {
        if !(1..=900).contains(&expires.checked_sub(issued)?)
            || !doc.valid(issued)
            || doc.phase(issued) != Phase::Active
        {
            return None;
        }
        let invitation = &doc.invitation.body;
        invitation.side(issuer)?;
        let ack = |side| doc.ack(side).map(|v| v.body.reference());
        Some(Self {
            invitation: invitation.reference(),
            initiator: ack(Side::Initiator)?,
            recipient: ack(Side::Recipient)?,
            issuer: issuer.clone(),
            protocol: PROTOCOL.into(),
            issued,
            expires,
        })
    }
}

impl Signed<Access> {
    pub fn allows(&self, doc: &Transcript, side: Side, now: i64) -> bool {
        let b = &self.body;
        let issuer = &doc.invitation.body.endpoint(side).guild;
        (b.issued..b.expires).contains(&now)
            && bounded(self)
            && self.authentic(&issuer.key)
            && Access::proposal(doc, issuer, b.issued, b.expires).as_ref() == Some(b)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agreement {
    pub initiator: Signed<Access>,
    pub recipient: Signed<Access>,
}

impl Agreement {
    pub fn reference(&self) -> String {
        let p = SigningPayload::new("hearth/capacity/agreement/v1")
            .field(self.initiator.body.reference())
            .field(self.recipient.body.reference());
        sha256_hex(p.as_bytes())
    }

    pub fn permits(&self, doc: &Transcript, home: &Guild, peer: &Guild, now: i64) -> bool {
        let invite = &doc.invitation.body;
        let Some(side) = invite.side(home) else {
            return false;
        };
        &invite.endpoint(side.other()).guild == peer
            && bounded(self)
            && doc.valid(now)
            && doc.phase(now) == Phase::Active
            && self.initiator.allows(doc, Side::Initiator, now)
            && self.recipient.allows(doc, Side::Recipient, now)
    }

    pub fn expires_ms(&self) -> Option<i64> {
        self.initiator
            .body
            .expires
            .min(self.recipient.body.expires)
            .checked_mul(1000)
    }
}
