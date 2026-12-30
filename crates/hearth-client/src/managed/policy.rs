use super::*;
use hearth_core::WorkloadPrimitive;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub host: Host,
    pub requester: Account,
    pub role: Role,
    pub primitive: WorkloadPrimitive,
    pub runtime: String,
    pub model: String,
    pub memory_gib: u32,
    pub slots: u32,
    pub revision: u32,
    pub local_barrier: u32,
    pub stop_revision: u32,
    pub begins: i64,
    pub ends: i64,
}

impl Policy {
    pub fn digest(&self) -> Option<String> {
        let owner = &self.host.owner;
        let requester = &self.requester;
        if !self.host.valid()
            || !requester.valid()
            || owner.guild != requester.guild
            || requester.key == self.host.device.execution
            || requester.key == self.host.enforcer
            || match self.role {
                Role::Generate => owner != requester,
                Role::Score => {
                    owner.key == requester.key
                        || owner.member.eq_ignore_ascii_case(&requester.member)
                }
            }
            || self.primitive == WorkloadPrimitive::TrainLocalStep
            || !runtime(&self.runtime)
            || !digest(&self.model)
            || self.memory_gib == 0
            || self.slots != 1
            || self.revision == 0
            || self.begins <= 0
            || self.ends <= self.begins
        {
            return None;
        }
        let fields = self
            .host
            .fields(SigningPayload::new("hearth/managed/policy/v1"));
        let p = requester
            .fields(fields)
            .field(self.role.code())
            .field(self.primitive.as_str())
            .field(&self.runtime)
            .field(&self.model)
            .field(self.memory_gib.to_be_bytes())
            .field(self.slots.to_be_bytes())
            .field(self.revision.to_be_bytes())
            .field(self.local_barrier.to_be_bytes())
            .field(self.stop_revision.to_be_bytes())
            .field(self.begins.to_be_bytes())
            .field(self.ends.to_be_bytes());
        Some(sha256_hex(p.as_bytes()))
    }

    pub fn binds(&self, signed: &Signed<Offer>) -> bool {
        let offer = &signed.body;
        offer.owner == self.host.owner
            && offer.device == self.host.device
            && offer.instance == self.host.instance
            && offer.local_barrier == self.local_barrier
            && offer.stop_revision == self.stop_revision
            && offer.consent_revision == self.revision
            && self.begins <= offer.issued
            && offer.expires <= self.ends
            && self.digest().as_deref() == Some(offer.policy.as_str())
            && offer.valid()
            && signed.authentic(&self.host.device.execution)
    }

    pub fn allows(&self, job: &ApprovedJob, order: &Order, offer: &Signed<Offer>) -> bool {
        self.binds(offer)
            && self.host.owner == order.provider
            && &self.requester == job.requester()
            && self.requester == order.requester
            && self.model == job.model()
            && self.role == order.role
            && self.primitive == job.workload().primitive
            && self.memory_gib >= job.memory_gb()
            && job.workload().runtimes.contains(&self.runtime)
            && order.runtime_for(&offer.body.reference()) == Some(self.runtime.as_str())
            && job.id() == order.job
            && job.digest() == order.manifest
            && self.begins <= order.issued
            && order.expires <= self.ends
    }
}

impl Order {
    pub fn sign_for(
        self,
        key: &hearth_core::SecretKey,
        job: &ApprovedJob,
        offers: &[Signed<Offer>],
        writer_salt: Option<&str>,
        policies: &[Policy],
    ) -> Option<Signed<Order>> {
        if key.public_key() != self.provider.key
            || !self.fits(&self.provider, job, offers, writer_salt)
            || !self.matches_policies(job, offers, policies)
        {
            return None;
        }
        self.sign(key).ok()
    }

    fn matches_policies(
        &self,
        job: &ApprovedJob,
        offers: &[Signed<Offer>],
        policies: &[Policy],
    ) -> bool {
        policies.len() == offers.len()
            && policies.iter().zip(offers).enumerate().all(|(i, (p, o))| {
                p.allows(job, self, o)
                    && policies[..i].iter().all(|x| {
                        x.host.pool != p.host.pool
                            && x.host.enforcer != p.host.enforcer
                            && x.host.enforcer != p.host.device.execution
                            && x.host.device.execution != p.host.enforcer
                    })
            })
    }
}

impl Signed<Order> {
    pub fn permitted(
        &self,
        provider: &Account,
        job: &ApprovedJob,
        offers: &[Signed<Offer>],
        writer_salt: Option<&str>,
        policies: &[Policy],
    ) -> bool {
        self.approved_for(provider, job, offers, writer_salt)
            && self.body.matches_policies(job, offers, policies)
    }
}
