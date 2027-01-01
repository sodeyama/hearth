use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub order: String,
    pub offer: String,
    pub lease: String,
    pub shard: u32,
    pub attempt: u32,
    pub task: String,
    pub reservation: String,
    pub issued: i64,
    pub expires: i64,
}

impl Statement for Grant {
    fn valid(&self) -> bool {
        digest(&self.order)
            && digest(&self.offer)
            && id(&self.lease)
            && self.attempt > 0
            && digest(&self.task)
            && digest(&self.reservation)
            && period(self.issued, self.expires)
    }
}
impl Record for Grant {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/grant/v1")
            .field(&self.order)
            .field(&self.offer)
            .field(&self.lease)
            .field(self.shard.to_be_bytes())
            .field(self.attempt.to_be_bytes())
            .field(&self.task)
            .field(&self.reservation)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permit {
    pub grant: String,
    pub sequence: u32,
    pub predecessor: String,
    pub issued: i64,
    pub expires: i64,
}

impl Permit {
    pub const MAX_SPAN_MS: i64 = 60_000;
}

impl Statement for Permit {
    fn valid(&self) -> bool {
        digest(&self.grant)
            && (1..=32).contains(&self.sequence)
            && digest(&self.predecessor)
            && ((self.sequence == 1) == (self.predecessor == self.grant))
            && self.issued > 0
            && (1..=Self::MAX_SPAN_MS).contains(&self.expires.saturating_sub(self.issued))
    }
}

impl Record for Permit {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/managed/permit/v1")
            .field(&self.grant)
            .field(self.sequence.to_be_bytes())
            .field(&self.predecessor)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Permit {
    pub fn window_permit(&self) -> hearth_core::execution::Permit {
        hearth_core::execution::Permit {
            sequence: self.sequence,
            issued_ms: self.issued,
            expires_ms: self.expires,
        }
    }
}

impl Signed<Grant> {
    pub(super) fn linked_offer<'a>(
        &self,
        provider: &Account,
        order: &Signed<Order>,
        offers: &'a [Signed<Offer>],
        task: &Task,
    ) -> Option<&'a Offer> {
        let grant = &self.body;
        if !self.authentic(&provider.guild.key)
            || !grant.valid()
            || grant.order != order.body.reference()
            || grant.issued < order.body.issued
            || grant.expires > order.body.expires
            || task.role != order.body.role
            || task.job != order.body.job
            || task.runtime != order.body.runtime_for(&grant.offer)?
            || task.manifest != order.body.manifest
            || task.shard != grant.shard
            || task.digest()? != grant.task
        {
            return None;
        }
        offers
            .iter()
            .map(|s| &s.body)
            .find(|o| o.reference() == grant.offer)
    }

    pub fn permits(&self, controller: &str, chain: &[Signed<Permit>]) -> bool {
        if !self.body.valid() || !self.authentic(controller) || !(1..=32).contains(&chain.len()) {
            return false;
        }
        let grant = self.body.reference();
        let mut link = grant.clone();
        let mut issued = self.body.issued;
        let mut expires = self.body.expires;
        for (i, signed) in chain.iter().enumerate() {
            let permit = &signed.body;
            if !permit.valid()
                || !signed.authentic(controller)
                || permit.grant != grant
                || permit.predecessor != link
                || permit.sequence as usize != i + 1
                || permit.expires > self.body.expires
                || if i == 0 {
                    permit.issued != issued
                } else {
                    permit.issued <= issued || permit.issued >= expires
                }
            {
                return false;
            }
            link = permit.reference();
            issued = permit.issued;
            expires = permit.expires;
        }
        true
    }
}
