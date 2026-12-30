use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pledge {
    pub choice: String,
    pub bid: String,
    pub home: String,
    pub provider: String,
    pub charge: Charge,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Pledge {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/pledge/v1")
            .field(&self.choice)
            .field(&self.bid)
            .field(&self.home)
            .field(&self.provider)
            .field(self.charge.writer_ncu.to_bits().to_be_bytes())
            .field(self.charge.scores_ncu.to_bits().to_be_bytes())
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Pledge {
    pub fn quote(selection: &Selection, limits: &Limits, charge: Charge, now: i64) -> Option<Self> {
        let w = &selection.route.willing.body;
        let c = &selection.choice;
        let bid = &selection.bid;
        if !limits.covers(selection, now)
            || !c.authentic(&w.requester.guild.key)
            || !bid.offered(&selection.route, &w.writer.guild, c.body.issued)
            || c.body.bid != bid.body.reference()
            || c.body.expires > bid.body.expires
            || charge.writer_ncu <= 0.0
            || charge.scores_ncu <= 0.0
            || !charge.total().is_finite()
        {
            return None;
        }
        Some(Self {
            choice: c.body.reference(),
            bid: c.body.bid.clone(),
            home: limits.home.body.reference(),
            provider: limits
                .provider
                .as_ref()
                .map(|p| p.body.reference())
                .unwrap_or_default(),
            charge,
            issued: now,
            expires: c.body.expires.min(limits.expires()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preparation {
    pub limits: Limits,
    pub pledge: Signed<Pledge>,
}

impl Preparation {
    pub fn matches_choice(&self, s: &Selection, charge: Charge, now: i64) -> bool {
        let p = &self.pledge;
        let key = &s.route.willing.body.writer.guild.key;
        (p.body.issued..p.body.expires).contains(&now)
            && p.authentic(key)
            && Pledge::quote(s, &self.limits, charge, p.body.issued).as_ref() == Some(&p.body)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commitment {
    pub pledge: String,
    pub issued: i64,
}

impl Record for Commitment {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/commitment/v1")
            .field(&self.pledge)
            .field(self.issued.to_be_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Committed {
    pub preparation: Preparation,
    pub commitment: Signed<Commitment>,
}

impl Committed {
    pub fn matches_choice(&self, s: &Selection, charge: Charge, now: i64) -> bool {
        let home = &s.route.willing.body.requester.guild;
        let stamp = &self.commitment;
        let p = &self.preparation.pledge.body;
        (p.issued..=now).contains(&stamp.body.issued)
            && stamp.body.pledge == p.reference()
            && stamp.authentic(&home.key)
            && self.preparation.matches_choice(s, charge, now)
    }
}
