use super::*;
use crate::{
    invitation::Transcript,
    managed::{Host, Offer, Request, Statement},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub route: String,
    pub host: Host,
    pub memory_gib: u32,
    pub revision: u32,
    pub local_barrier: u32,
    pub stop_revision: u32,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Machine {
    fn payload(&self) -> SigningPayload {
        self.host
            .fields(SigningPayload::new("hearth/scoped/machine/v1").field(&self.route))
            .field(self.memory_gib.to_be_bytes())
            .field(self.revision.to_be_bytes())
            .field(self.local_barrier.to_be_bytes())
            .field(self.stop_revision.to_be_bytes())
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provision {
    pub machine: Signed<Machine>,
    pub offer: Signed<Offer>,
    pub request: Request,
}

pub struct LocalState<'a> {
    pub host: &'a Host,
    pub active_machine: Option<&'a str>,
    pub active_offer: &'a str,
    pub last_seen_ms: i64,
    pub begins_ms: i64,
    pub ends_ms: i64,
    pub revision: u32,
    pub local_barrier: u32,
    pub stop_revision: u32,
    pub reservation: &'a str,
    pub epoch: i64,
    pub memory_gib: u32,
}

fn disjoint(job: &ScopedJob, pin: &Host) -> bool {
    let d = job.draft();
    [&pin.enforcer, &pin.device.execution]
        .into_iter()
        .all(|key| {
            key != &d.review.requester.key
                && d.assignment.writers.iter().all(|a| key != &a.key)
                && d.operators.iter().all(|g| key != &g.key)
        })
}

impl Provision {
    pub fn eligible(
        &self,
        job: &ScopedJob,
        route: &Route,
        pin: &Host,
        doc: Option<&Transcript>,
        now: i64,
    ) -> bool {
        let m = &self.machine.body;
        let o = &self.offer.body;
        let h = &self.request.hold.body;
        let p = &self.request.poll.body;
        let ready = route.partner.as_ref().map_or(route.home.body.issued, |d| {
            d.body.issued.max(route.home.body.issued)
        });
        let min = job.draft().min_vram_gb;
        &m.host == pin
            && pin.valid()
            && disjoint(job, pin)
            && route.permits(job, &pin.owner, doc, now)
            && m.route == route.reference()
            && m.issued >= ready
            && m.expires <= route.expires()
            && self.machine.authentic(&pin.owner.key)
            && o.owner == pin.owner
            && o.device == pin.device
            && o.instance == pin.instance
            && o.local_barrier == m.local_barrier
            && o.stop_revision == m.stop_revision
            && o.consent_revision == m.revision
            && o.policy == m.reference()
            && id(&o.id)
            && o.issued >= m.issued
            && o.expires <= m.expires
            && o.valid()
            && self.offer.authentic(&pin.device.execution)
            && h.offer == o.reference()
            && h.issued >= o.issued
            && h.expires <= o.expires
            && (min..=m.memory_gib).contains(&h.memory_gib)
            && id(&p.id)
            && recent(p.issued, now)
            && self.request.current(pin, now)
    }

    pub fn current(
        &self,
        job: &ScopedJob,
        route: &Route,
        local: &LocalState<'_>,
        doc: Option<&Transcript>,
        now: i64,
    ) -> bool {
        self.authorized_until(job, route, local, doc, now).is_some()
    }

    pub fn authorized_until(
        &self,
        job: &ScopedJob,
        route: &Route,
        local: &LocalState<'_>,
        doc: Option<&Transcript>,
        now: i64,
    ) -> Option<i64> {
        let m = &self.machine.body;
        let h = &self.request.hold.body;
        let presence = local
            .last_seen_ms
            .checked_add(1000 * crate::device::FRESH)?;
        let until = presence
            .min(h.expires)
            .min(self.request.poll.body.issued.saturating_add(60_000));
        (local.active_machine == Some(m.reference().as_str())
            && local.active_offer == self.offer.body.reference()
            && local.local_barrier == m.local_barrier
            && local.stop_revision == m.stop_revision
            && local.revision == m.revision
            && local.reservation == h.reservation
            && local.epoch == h.epoch
            && local.memory_gib == h.memory_gib
            && local.begins_ms > 0
            && local.begins_ms <= h.issued
            && h.expires <= local.ends_ms
            && local.last_seen_ms > 0
            && (local.last_seen_ms..until).contains(&now)
            && self.eligible(job, route, local.host, doc, now))
        .then_some(until)
    }
}
