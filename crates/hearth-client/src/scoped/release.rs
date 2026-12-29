use super::*;
use crate::{
    introduction::Guild,
    managed::{Ending, Handback, Host, Statement, Surrender},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BidBinding {
    pub bid: String,
    pub poll: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms: Option<(String, String)>,
}

impl Record for BidBinding {
    fn payload(&self) -> SigningPayload {
        if let Some((home, provider)) = &self.terms {
            return SigningPayload::new("hearth/scoped/binding/v2")
                .field(&self.bid)
                .field(&self.poll)
                .field(home)
                .field(provider);
        }
        SigningPayload::new("hearth/scoped/binding/v1")
            .field(&self.bid)
            .field(&self.poll)
    }
}

impl BidBinding {
    pub fn permits_terms(&self, b: &Bid, route: &Route, limits: &Limits) -> bool {
        self.terms.as_ref().is_none_or(|refs| {
            *refs == limits.references()
                && b.expires <= limits.expires()
                && limits.covers_route(route, b.issued)
        })
    }
}

impl Signed<BidBinding> {
    pub fn binds(&self, pin: &Host, p: &Provision, bid: &Signed<Bid>) -> bool {
        let at = bid.body.issued;
        let h = &p.request.hold.body;
        let m = &p.machine.body;
        let o = &p.offer.body;
        &m.host == pin
            && pin.valid()
            && self.authentic(&pin.owner.guild.key)
            && self.body.bid == bid.body.reference()
            && self
                .body
                .terms
                .as_ref()
                .is_none_or(|(a, b)| is_lower_hex(a, 64) && (b.is_empty() || is_lower_hex(b, 64)))
            && self.body.poll == p.request.poll.body.reference()
            && bid.authentic(&pin.owner.guild.key)
            && bid.body.route == m.route
            && h.offer == o.reference()
            && o.policy == m.reference()
            && p.machine.authentic(&pin.owner.key)
            && p.offer.authentic(&pin.device.execution)
            && o.owner == pin.owner
            && o.device == pin.device
            && o.instance == pin.instance
            && p.request.current(pin, at)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NoStart {
    pub handback: Signed<Handback>,
    pub surrender: Signed<Surrender>,
}

impl NoStart {
    pub fn confirms(
        &self,
        pin: &Host,
        p: &Provision,
        bid: &Signed<Bid>,
        binding: &Signed<BidBinding>,
        choice: Option<&Signed<Choice>>,
        now: i64,
    ) -> bool {
        let h = &self.handback.body;
        let s = &self.surrender.body;
        let b = bid.body.reference();
        if !binding.binds(pin, p, bid) {
            return false;
        }
        let earliest = match choice {
            None => bid.body.issued,
            Some(c) if c.body.bid == b && c.body.issued >= bid.body.issued => c.body.issued,
            Some(_) => return false,
        };
        h.valid()
            && h.ending == Ending::NoStart
            && h.unit.is_empty()
            && h.grant == b
            && h.reservation == p.request.hold.body.reservation
            && h.observed >= earliest
            && self.handback.authentic(&pin.enforcer)
            && s.valid()
            && s.grant == b
            && s.handback == h.reference()
            && (h.observed..=now).contains(&s.issued)
            && self.surrender.authentic(&pin.device.execution)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub bid: String,
    pub choice: String,
    pub issued: i64,
}

impl Record for Release {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/release/v1")
            .field(&self.bid)
            .field(&self.choice)
            .field("no_start")
            .field(self.issued.to_be_bytes())
    }
}

impl Signed<Release> {
    pub fn ends_bid(
        &self,
        issuer: &Guild,
        bid: &Signed<Bid>,
        choice: Option<&Signed<Choice>>,
        now: i64,
    ) -> bool {
        let r = &self.body;
        issuer.valid()
            && bid.authentic(&issuer.key)
            && self.authentic(&issuer.key)
            && r.bid == bid.body.reference()
            && (bid.body.issued..=now).contains(&r.issued)
            && match choice {
                Some(c) => {
                    c.body.bid == r.bid
                        && r.choice == c.body.reference()
                        && (bid.body.issued..=r.issued).contains(&c.body.issued)
                }
                None => r.choice.is_empty(),
            }
    }
}
