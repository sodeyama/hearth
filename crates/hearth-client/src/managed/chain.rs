use super::*;
use std::cmp::Ordering;

#[derive(Clone, Copy)]
pub enum Basis<'a> {
    Generation(&'a str),
    Scoring(&'a Draw),
}

#[derive(Clone, Copy)]
pub struct Assignment<'a> {
    pub job: &'a ApprovedJob,
    pub basis: Basis<'a>,
    pub order: &'a Signed<Order>,
    pub offers: &'a [Signed<Offer>],
    pub grant: &'a Signed<Grant>,
    pub task: &'a Task,
}

impl<'a> Assignment<'a> {
    pub fn selected(&self, provider: &Account) -> Option<&'a Offer> {
        if self.order.body.is_isolated() {
            return None;
        }
        self.selection(provider)
    }

    pub(super) fn selection(&self, provider: &Account) -> Option<&'a Offer> {
        let salt = match self.basis {
            Basis::Generation(salt) if self.task.role == Role::Generate => Some(salt),
            Basis::Scoring(draw) if draw.matches(self.task) => None,
            _ => return None,
        };
        if !self.job.covers(self.task)
            || !self
                .order
                .approved_for(provider, self.job, self.offers, salt)
        {
            return None;
        }
        self.grant
            .linked_offer(provider, self.order, self.offers, self.task)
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
        expected: &CheckedResult,
        recorded_stops: &[Event],
        accepted: i64,
    ) -> bool {
        self.matches_commitment(
            provider,
            assignment,
            expected.commitment(),
            recorded_stops,
            accepted,
        )
    }

    pub(super) fn matches_commitment(
        &self,
        provider: &Account,
        assignment: Assignment<'_>,
        expected: &Commitment,
        recorded_stops: &[Event],
        accepted: i64,
    ) -> bool {
        let Some(offer) = assignment.selected(provider) else {
            return false;
        };
        if &offer.owner != provider {
            return false;
        }
        self.checked_sequence(
            offer,
            assignment.grant,
            assignment.task.role,
            expected,
            recorded_stops,
            accepted,
        )
    }

    pub(crate) fn checked_sequence(
        &self,
        offer: &Offer,
        grant: &Signed<Grant>,
        role: Role,
        expected: &Commitment,
        recorded_stops: &[Event],
        accepted: i64,
    ) -> bool {
        let execution = &offer.device.execution;
        if expected.task() != grant.body.task
            || self.applied.is_empty()
            || self.applied.len() > 32
            || recorded_stops.len() > 32
            || self.events.len() != self.applied.len() + recorded_stops.len() + 3
            || !grant.permits(&offer.owner.guild.key, self.applied)
            || !self.delivery.body.valid()
            || !self.delivery.authentic(execution)
        {
            return false;
        }
        let reference = grant.body.reference();
        let mut previous = reference.clone();
        let mut time = grant.body.issued;
        let mut current = &self.applied[0].body;
        let mut barriers = (offer.local_barrier, offer.stop_revision);
        let first_stop = self.applied.len() + 1;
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
            {
                return false;
            }
            let kind = match i {
                0 => Kind::Claim,
                1 => Kind::Started,
                _ if i == total - 2 => Kind::Finished,
                _ if i == total - 1 => Kind::Released,
                _ if i < first_stop => {
                    current = &self.applied[i - 1].body;
                    Kind::Renewed
                }
                _ => {
                    let position = i - first_stop;
                    if !matches!(e.kind, Kind::Intake | Kind::Finish)
                        || e != &recorded_stops[position]
                        || recorded_stops[..position].iter().any(|s| s.stop == e.stop)
                        || !matches!(
                            (
                                e.local_barrier.cmp(&barriers.0),
                                e.stop_revision.cmp(&barriers.1)
                            ),
                            (Ordering::Greater, Ordering::Equal)
                                | (Ordering::Equal, Ordering::Greater)
                        )
                    {
                        return false;
                    }
                    barriers = (e.local_barrier, e.stop_revision);
                    e.kind
                }
            };
            if e.kind != kind
                || (e.local_barrier, e.stop_revision) != barriers
                || e.permit != current.reference()
                || e.observed < current.issued
                || e.observed >= current.expires
                || (i >= total - 2 && e.result != expected.digest())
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
            && d.role == role
            && d.result == expected.digest()
            && d.bytes == expected.bytes()
            && d.issued >= time
            && d.issued <= accepted
            && accepted < current.expires
    }

    pub fn acknowledged(
        &self,
        provider: &Account,
        assignment: Assignment<'_>,
        expected: &CheckedResult,
        recorded_stops: &[Event],
        receipt: &Signed<Accepted>,
    ) -> bool {
        let a = &receipt.body;
        a.valid()
            && receipt.authentic(&provider.guild.key)
            && a.grant == self.delivery.body.grant
            && a.permit == self.delivery.body.permit
            && a.delivery == self.delivery.body.reference()
            && self.matches(provider, assignment, expected, recorded_stops, a.accepted)
    }
}
