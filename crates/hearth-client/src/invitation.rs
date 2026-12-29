use crate::introduction::{Guild, Record, Signed, interval};
use hearth_core::SigningPayload;
use hearth_core::names::is_lower_hex;
use reqwest::Url;
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

mod agreement;
#[cfg(test)]
pub(crate) use agreement::agreement_fixture;
pub use agreement::{Operation, Phase};

pub const PROTOCOL: &str = "introduction/1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub guild: Guild,
    pub origin: String,
}

impl Endpoint {
    fn valid(&self) -> bool {
        self.guild.valid()
            && self.origin.len() <= 2048
            && Url::parse(&self.origin).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.path() == "/"
                    && url.as_str() == self.origin
            })
    }

    fn fields(&self, payload: SigningPayload) -> SigningPayload {
        payload
            .field(&self.guild.domain)
            .field(&self.guild.key)
            .field(&self.origin)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Initiator,
    Recipient,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Self::Initiator => "initiator",
            Self::Recipient => "recipient",
        }
    }
    pub fn other(self) -> Self {
        match self {
            Self::Initiator => Self::Recipient,
            Self::Recipient => Self::Initiator,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invitation {
    pub id: String,
    pub initiator: Endpoint,
    pub recipient: Endpoint,
    pub protocol: String,
    pub issued: i64,
    pub expires: i64,
}

impl Invitation {
    pub fn endpoint(&self, side: Side) -> &Endpoint {
        match side {
            Side::Initiator => &self.initiator,
            Side::Recipient => &self.recipient,
        }
    }
    pub fn side(&self, home: &Guild) -> Option<Side> {
        [Side::Initiator, Side::Recipient]
            .into_iter()
            .find(|&s| &self.endpoint(s).guild == home)
    }
    pub fn valid(&self) -> bool {
        let (a, b) = (&self.initiator, &self.recipient);
        self.protocol == PROTOCOL
            && is_lower_hex(&self.id, 32)
            && interval(self.issued, self.expires)
            && a.valid()
            && b.valid()
            && a.guild.domain != b.guild.domain
            && a.guild.key != b.guild.key
            && a.origin != b.origin
    }

    pub fn live(&self, at: i64) -> bool {
        (self.issued..self.expires).contains(&at)
    }
}

impl Record for Invitation {
    fn payload(&self) -> SigningPayload {
        let p = SigningPayload::new("hearth/introduction/invitation/v1").field(&self.id);
        self.recipient
            .fields(self.initiator.fields(p))
            .field(&self.protocol)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub invitation: String,
    pub side: Side,
    pub approved: i64,
}
impl Record for Approval {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/introduction/approval/v1")
            .field(&self.invitation)
            .field(self.side.name())
            .field(self.approved.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ack {
    pub invitation: String,
    pub initiator: String,
    pub recipient: String,
    pub side: Side,
    pub acknowledged: i64,
}
impl Record for Ack {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/introduction/ack/v1")
            .field(&self.invitation)
            .field(&self.initiator)
            .field(&self.recipient)
            .field(self.side.name())
            .field(self.acknowledged.to_be_bytes())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Decline,
    Cancel,
    Withdraw,
}
impl Reason {
    fn name(self) -> &'static str {
        match self {
            Self::Decline => "decline",
            Self::Cancel => "cancel",
            Self::Withdraw => "withdraw",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct End {
    pub invitation: String,
    pub side: Side,
    pub reason: Reason,
    pub ended: i64,
}
impl Record for End {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/introduction/end/v1")
            .field(&self.invitation)
            .field(self.side.name())
            .field(self.reason.name())
            .field(self.ended.to_be_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transcript {
    pub invitation: Signed<Invitation>,
    pub approvals: Vec<Signed<Approval>>,
    pub acknowledgements: Vec<Signed<Ack>>,
    pub endings: Vec<Signed<End>>,
}

impl Transcript {
    pub fn approval(&self, side: Side) -> Option<&Signed<Approval>> {
        self.approvals
            .iter()
            .find(|record| record.body.side == side)
    }
    pub fn ack(&self, side: Side) -> Option<&Signed<Ack>> {
        self.acknowledgements
            .iter()
            .find(|record| record.body.side == side)
    }
    pub fn ending(&self, side: Side) -> Option<&Signed<End>> {
        self.endings.iter().find(|record| record.body.side == side)
    }

    pub fn acknowledgement(&self, side: Side, at: i64) -> Option<Ack> {
        let left = &self.approval(Side::Initiator)?.body;
        let right = &self.approval(Side::Recipient)?.body;
        (at >= left.approved && at >= right.approved).then(|| Ack {
            invitation: self.invitation.body.reference(),
            initiator: left.reference(),
            recipient: right.reference(),
            side,
            acknowledged: at,
        })
    }

    pub fn valid(&self, now: i64) -> bool {
        let t = &self.invitation.body;
        if !t.valid()
            || t.issued > now
            || !self.invitation.authentic(&t.initiator.guild.key)
            || !serde_json::to_vec(self).is_ok_and(|doc| doc.len() <= crate::introduction::LIMIT)
        {
            return false;
        }
        let reference = t.reference();
        let keys = |s| &t.endpoint(s).guild.key;
        fn one_per_side(mut sides: impl Iterator<Item = Side>) -> bool {
            match (sides.next(), sides.next()) {
                (Some(a), Some(b)) => a != b && sides.next().is_none(),
                _ => true,
            }
        }
        one_per_side(self.approvals.iter().map(|p| p.body.side))
            && one_per_side(self.acknowledgements.iter().map(|p| p.body.side))
            && one_per_side(self.endings.iter().map(|p| p.body.side))
            && self.approvals.iter().all(|s| {
                let a = &s.body;
                a.invitation == reference
                    && t.live(a.approved)
                    && a.approved <= now
                    && s.authentic(keys(a.side))
            })
            && self.acknowledgements.iter().all(|s| {
                let a = &s.body;
                t.live(a.acknowledged)
                    && a.acknowledged <= now
                    && self.acknowledgement(a.side, a.acknowledged).as_ref() == Some(a)
                    && s.authentic(keys(a.side))
            })
            && self.endings.iter().all(|s| {
                let a = &s.body;
                a.invitation == reference
                    && a.ended >= t.issued
                    && a.ended <= now
                    && match a.reason {
                        Reason::Cancel => a.side == Side::Initiator && t.live(a.ended),
                        Reason::Decline => a.side == Side::Recipient && t.live(a.ended),
                        Reason::Withdraw => true,
                    }
                    && s.authentic(keys(a.side))
            })
    }
}
