use super::*;
use crate::managed::{Ending, Grant, Permit, Role, Statement, Trace, WritingProof};
use hearth_core::ShardOutput;

pub struct WritingEvidence<'a> {
    pub provision: &'a Provision,
    pub binding: &'a Signed<BidBinding>,
    pub grant: &'a Signed<Grant>,
    pub permit: &'a Signed<Permit>,
    pub returned: &'a WritingProof,
}

impl Replay<'_> {
    pub fn check_private(
        &self,
        state: &LocalState<'_>,
        e: &WritingEvidence<'_>,
        out: &ShardOutput,
        answers: &[f64],
        observed: i64,
    ) -> Option<Written> {
        let s = self.selection;
        let c = &s.choice.body;
        let p = e.provision;
        let held = &p.request.hold.body;
        let g = &e.grant.body;
        let pin = state.host;
        if !self.observed(observed)
            || !self.observed(g.issued)
            || g.issued > observed
            || !e.binding.binds(pin, p, &s.bid)
            || pin.owner != s.route.willing.body.writer
            || !p.eligible(&self.job, &s.route, pin, self.link, s.bid.body.issued)
            || g.expires > self.scope.expires
            || g.expires > p.authorized_until(&self.job, &s.route, state, self.link, g.issued)?
            || g.order != self.scope.reference()
            || g.offer != held.offer
            || g.reservation != held.reservation
            || g.lease != c.lease
            || g.attempt != c.attempt
            || g.shard != c.shard
        {
            return None;
        }
        let r = e.returned;
        let h = &r.handback.body;
        if !h.valid()
            || !r.handback.authentic(&pin.enforcer)
            || h.ending != Ending::Finished
            || h.grant != g.reference()
            || h.reservation != g.reservation
            || !(r.events[2].body.observed..=r.events[3].body.observed).contains(&h.observed)
        {
            return None;
        }
        let checked = self.job.check_writing(s, out, answers)?;
        let t = Trace {
            applied: std::slice::from_ref(e.permit),
            events: &r.events,
            delivery: &r.delivery,
        };
        if h.result != checked.commitment().digest()
            || !t.checked_sequence(
                &p.offer.body,
                e.grant,
                Role::Generate,
                checked.commitment(),
                &[],
                observed,
            )
        {
            return None;
        }
        self.record(out, &checked, observed)
    }
}
