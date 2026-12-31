use crate::{
    auth::sha256_hex,
    device::Target,
    document::{Record, Signed, decode},
    introduction::Guild,
};
use hearth_core::{
    SigningPayload,
    names::{is_handle, is_lower_hex},
    validate_public_key,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

mod barrier;
mod binding;
pub use binding::{Binding, BindingRequest, Enrollment, Registration};
mod chain;
pub use barrier::{Attestation, Barrier, Cessation, Host, Proof, Stage};
mod grant;
mod handback;
pub use chain::{Assignment, Basis, Trace};
pub use handback::{Ending, Handback, Surrender};
mod lifecycle;
mod manifest;
mod order;
pub use order::OrderRuntime;
mod plan;
mod policy;
mod poll;
pub use lifecycle::{Accepted, Delivery, Event, Kind};
pub use manifest::approval::{ScopeApproval, ScopedJob};
pub use manifest::roster::{Mode, Review, Roster, ScopeDraft};
pub use manifest::{ApprovedJob, Inventory, Preview};
pub use plan::{Award, Disposition, OwnerPlan};
pub use policy::Policy;
pub use poll::{Allocation, Outcome, Poll, PoolHold, Request};
mod results;
mod started;
pub use started::StartReport;
mod stop;
pub use stop::StopStamp;
mod tally;
mod task;
pub mod trial;
pub mod view;
mod writing;
pub use grant::{Grant, Permit};
pub use results::{CheckedResult, Draw};
pub use tally::{Counts, StopSet};
pub use writing::{OwnerRun, WritingProof};
#[cfg(test)]
mod tests;
pub use task::{Commitment, Task};

const MAX_DEVICES: usize = 32;
const MAX_LIFETIME: i64 = 900_000;

fn digest(value: &str) -> bool {
    is_lower_hex(value, 64)
}
fn id(value: &str) -> bool {
    is_lower_hex(value, 32)
}
fn period(start: i64, end: i64) -> bool {
    start > 0 && (1..=MAX_LIFETIME).contains(&end.saturating_sub(start))
}

pub(crate) fn runtime(value: &str) -> bool {
    value
        .split_once("@sha256:")
        .is_some_and(|(name, hash)| matches!(name, "hearth/mlx-lm" | "hearth/vllm") && digest(hash))
}

pub trait Statement: Record + DeserializeOwned {
    fn valid(&self) -> bool;
}

pub fn read<T: Statement>(bytes: &[u8], expected_key: &str) -> Option<Signed<T>> {
    let doc: Signed<T> = decode(bytes).ok()?;
    (doc.body.valid() && doc.authentic(expected_key)).then_some(doc)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Generate,
    Score,
}

impl Role {
    fn code(self) -> &'static str {
        match self {
            Self::Generate => "generate",
            Self::Score => "score",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub guild: Guild,
    pub member: String,
    pub key: String,
}

impl Account {
    pub fn valid(&self) -> bool {
        self.guild.valid()
            && self
                .member
                .rsplit_once('@')
                .is_some_and(|(handle, guild)| is_handle(handle) && guild == self.guild.domain)
            && self.key != self.guild.key
            && validate_public_key(&self.key).is_ok()
    }
    pub(crate) fn fields(&self, p: SigningPayload) -> SigningPayload {
        p.field(&self.guild.domain)
            .field(&self.guild.key)
            .field(&self.member)
            .field(&self.key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub target: Target,
    pub pairing: String,
    pub execution: String,
}

impl Device {
    fn valid(&self, owner: &Account) -> bool {
        self.target.valid()
            && digest(&self.pairing)
            && validate_public_key(&self.execution).is_ok()
            && self.execution != owner.key
            && self.execution != owner.guild.key
    }
    fn fields(&self, p: SigningPayload) -> SigningPayload {
        p.field(&self.target.id)
            .field(self.target.generation.to_be_bytes())
            .field(&self.pairing)
            .field(&self.execution)
    }
}

fn ordered(owner: &Account, devices: &[&Device]) -> bool {
    (1..=MAX_DEVICES).contains(&devices.len())
        && devices.iter().enumerate().all(|(i, d)| {
            d.valid(owner)
                && devices[..i].iter().all(|prior| {
                    prior.target.id < d.target.id
                        && prior.pairing != d.pairing
                        && prior.execution != d.execution
                })
        })
}

pub fn scope(owner: &Account, devices: &[Device], salt: &str) -> Option<String> {
    let list: Vec<_> = devices.iter().collect();
    if !id(salt) || !owner.valid() || !ordered(owner, &list) {
        return None;
    }
    let mut p = owner
        .fields(SigningPayload::new("hearth/managed/scope/v1").field(salt))
        .field((devices.len() as u32).to_be_bytes());
    for device in devices {
        p = device.fields(p)
    }
    Some(sha256_hex(p.as_bytes()))
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub owner: Account,
    pub device: Device,
    pub instance: String,
    pub local_barrier: u32,
    pub stop_revision: u32,
    pub consent_revision: u32,
    pub policy: String,
    pub id: String,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Offer {
    fn payload(&self) -> SigningPayload {
        self.device
            .fields(
                self.owner
                    .fields(SigningPayload::new("hearth/managed/offer/v1")),
            )
            .field(&self.instance)
            .field(self.local_barrier.to_be_bytes())
            .field(self.stop_revision.to_be_bytes())
            .field(self.consent_revision.to_be_bytes())
            .field(&self.policy)
            .field(&self.id)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Statement for Offer {
    fn valid(&self) -> bool {
        self.owner.valid()
            && self.device.valid(&self.owner)
            && self.consent_revision > 0
            && digest(&self.policy)
            && id(&self.instance)
            && id(&self.id)
            && period(self.issued, self.expires)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub provider: Account,
    pub requester: Account,
    pub job: String,
    pub manifest: String,
    pub role: Role,
    pub runtime: OrderRuntime,
    pub limit: u32,
    pub generation: u32,
    pub id: String,
    pub issued: i64,
    pub expires: i64,
    pub offers: Vec<String>,
}

impl Record for Order {
    fn payload(&self) -> SigningPayload {
        let p = self
            .requester
            .fields(
                self.provider
                    .fields(SigningPayload::new(self.runtime.domain())),
            )
            .field(&self.job)
            .field(&self.manifest)
            .field(self.role.code());
        let p = self
            .runtime
            .fields(p)
            .field(self.limit.to_be_bytes())
            .field(self.generation.to_be_bytes())
            .field(&self.id)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
            .field(
                u32::try_from(self.offers.len())
                    .unwrap_or(u32::MAX)
                    .to_be_bytes(),
            );
        self.offers.iter().fold(p, SigningPayload::field)
    }
}

impl Statement for Order {
    fn valid(&self) -> bool {
        self.provider.valid()
            && self.requester.valid()
            && self.provider.guild == self.requester.guild
            && match self.role {
                Role::Generate => self.requester == self.provider,
                Role::Score => {
                    !self
                        .requester
                        .member
                        .eq_ignore_ascii_case(&self.provider.member)
                        && self.requester.key != self.provider.key
                }
            }
            && id(&self.job)
            && digest(&self.manifest)
            && self.runtime.valid(self.role, self.offers.len())
            && self.generation > 0
            && id(&self.id)
            && period(self.issued, self.expires)
            && (1..=MAX_DEVICES).contains(&self.offers.len())
            && (1..=self.offers.len()).contains(&(self.limit as usize))
            && self
                .offers
                .iter()
                .enumerate()
                .all(|(i, x)| digest(x) && !self.offers[..i].contains(x))
    }
}

impl Order {
    fn fits(
        &self,
        provider: &Account,
        job: &ApprovedJob,
        offers: &[Signed<Offer>],
        writer_salt: Option<&str>,
    ) -> bool {
        if &self.requester != job.requester()
            || self.job != job.id()
            || self.manifest != job.digest()
            || !self.runtime.approved(job)
            || !self.includes(provider, offers)
        {
            return false;
        }
        match (self.role, writer_salt) {
            (Role::Score, None) => true,
            (Role::Generate, Some(salt)) => {
                let devices: Vec<_> = offers.iter().map(|x| x.body.device.clone()).collect();
                job.writer_scope(&devices, salt)
            }
            _ => false,
        }
    }

    fn includes(&self, provider: &Account, offers: &[Signed<Offer>]) -> bool {
        let order = self;
        if &order.provider != provider || !order.valid() || order.offers.len() != offers.len() {
            return false;
        }
        let list: Vec<_> = offers.iter().map(|o| &o.body.device).collect();
        ordered(provider, &list)
            && offers.iter().enumerate().all(|(i, signed)| {
                let offer = &signed.body;
                offer.valid()
                    && signed.authentic(&offer.device.execution)
                    && offer.owner == *provider
                    && offer.device.execution != order.requester.key
                    && offer.issued <= order.issued
                    && order.expires <= offer.expires
                    && offer.reference() == order.offers[i]
                    && offers[..i]
                        .iter()
                        .all(|x| x.body.id != offer.id && x.body.instance != offer.instance)
            })
    }
}

impl Signed<Order> {
    pub fn approved_for(
        &self,
        provider: &Account,
        job: &ApprovedJob,
        offers: &[Signed<Offer>],
        writer_salt: Option<&str>,
    ) -> bool {
        self.authentic(&provider.key) && self.body.fits(provider, job, offers, writer_salt)
    }
    #[cfg(test)]
    fn covers(&self, provider: &Account, offers: &[Signed<Offer>]) -> bool {
        self.authentic(&provider.key) && self.body.includes(provider, offers)
    }
}
