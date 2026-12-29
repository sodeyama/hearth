use super::*;

#[derive(Clone, Copy)]
pub struct Assignment<'a> {
    pub order: &'a Signed<Order>,
    pub offers: &'a [Signed<Offer>],
    pub grant: &'a Signed<Grant>,
    pub task: &'a Task,
}

impl<'a> Assignment<'a> {
    pub fn selected(&self, provider: &Account) -> Option<&'a Offer> {
        self.grant
            .selected(provider, self.order, self.offers, self.task)
    }
}

pub struct Trace<'a> {
    pub applied: &'a [Signed<Permit>],
    pub events: &'a [Signed<Event>],
    pub delivery: &'a Signed<Delivery>,
}

impl Trace<'_> {
    pub fn matches(
        &self,
        provider: &Account,
        assignment: Assignment<'_>,
        expected: &Commitment,
        accepted: i64,
    ) -> bool {
        let Some(offer) = assignment.selected(provider) else {
            return false;
        };
        let grant = assignment.grant;
        let execution = &offer.device.execution;
        if self.applied.is_empty()
            || self.applied.len() > (grant.body.expires - grant.body.issued) as usize
            || self.events.len() != self.applied.len() + 3
            || !grant.permits(&provider.guild.key, self.applied)
            || !self.delivery.body.valid()
            || !self.delivery.authentic(execution)
        {
            return false;
        }
        let reference = grant.body.reference();
        let mut previous = reference.clone();
        let mut time = grant.body.issued;
        let mut current = &self.applied[0].body;
        let total = self.events.len();
        for (i, signed) in self.events.iter().enumerate() {
            let e = &signed.body;
            if !e.valid()
                || !signed.authentic(execution)
                || e.grant != reference
                || e.sequence as usize != i + 1
                || e.previous != previous
                || e.observed < time
                || e.observed >= current.expires
                || e.local_barrier != offer.local_barrier
                || e.stop_revision != offer.stop_revision
            {
                return false;
            }
            let kind = match i {
                0 => Kind::Claim,
                1 => Kind::Started,
                _ if i == total - 2 => Kind::Finished,
                _ if i == total - 1 => Kind::Released,
                _ => {
                    current = &self.applied[i - 1].body;
                    Kind::Renewed
                }
            };
            if e.kind != kind
                || e.permit != current.reference()
                || e.observed < current.issued
                || e.observed >= current.expires
                || (i >= total - 2 && e.result != expected.digest)
            {
                return false;
            }
            previous = e.reference();
            time = e.observed;
        }
        let d = &self.delivery.body;
        d.grant == reference
            && d.event == previous
            && d.permit == current.reference()
            && d.role == assignment.task.role
            && d.result == expected.digest
            && d.bytes == expected.bytes
            && d.issued >= time
            && d.issued <= accepted
            && accepted < current.expires
    }

    pub fn acknowledged(
        &self,
        provider: &Account,
        assignment: Assignment<'_>,
        expected: &Commitment,
        receipt: &Signed<Accepted>,
    ) -> bool {
        let a = &receipt.body;
        a.valid()
            && receipt.authentic(&provider.guild.key)
            && a.grant == self.delivery.body.grant
            && a.permit == self.delivery.body.permit
            && a.delivery == self.delivery.body.reference()
            && self.matches(provider, assignment, expected, a.accepted)
    }
}
