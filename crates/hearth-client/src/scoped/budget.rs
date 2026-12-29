use super::*;
use crate::introduction::Guild;
use hearth_core::{models::scoring_price, most_to_score};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    pub route: String,
    pub issuer: Guild,
    pub max_open: u32,
    pub exposure_ncu: f64,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Terms {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/terms/v1")
            .field(&self.route)
            .field(&self.issuer.domain)
            .field(&self.issuer.key)
            .field(self.max_open.to_be_bytes())
            .field(self.exposure_ncu.to_bits().to_be_bytes())
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Signed<Terms> {
    fn applies(&self, route: &Route, guild: &Guild, now: i64) -> bool {
        let t = &self.body;
        t.max_open > 0
            && t.exposure_ncu.is_finite()
            && !t.exposure_ncu.is_sign_negative()
            && t.issued > 0
            && t.issued >= route.home.body.issued
            && route
                .partner
                .as_ref()
                .is_none_or(|p| p.body.issued <= t.issued)
            && t.expires <= route.expires()
            && (t.issued..t.expires).contains(&now)
            && t.route == route.reference()
            && t.issuer == *guild
            && self.authentic(&guild.key)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub home: Signed<Terms>,
    pub provider: Option<Signed<Terms>>,
}

impl Limits {
    pub fn references(&self) -> (String, String) {
        (
            self.home.body.reference(),
            self.provider
                .as_ref()
                .map(|v| v.body.reference())
                .unwrap_or_default(),
        )
    }

    pub fn covers(&self, s: &Selection, now: i64) -> bool {
        let c = &s.choice.body;
        (c.issued..c.expires).contains(&now) && self.covers_route(&s.route, now)
    }

    pub fn covers_route(&self, route: &Route, now: i64) -> bool {
        let w = &route.willing.body;
        let local = &w.requester.guild;
        let working = &w.writer.guild;
        if !self.home.applies(route, local, now) {
            return false;
        }
        match self.provider.as_ref() {
            Some(remote) => {
                local != working && route.partner.is_some() && remote.applies(route, working, now)
            }
            None => local == working && route.partner.is_none(),
        }
    }
    pub fn expires(&self) -> i64 {
        let home = self.home.body.expires;
        self.provider
            .as_ref()
            .map_or(home, |p| home.min(p.body.expires))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Charge {
    pub writer_ncu: f64,
    pub scores_ncu: f64,
}

impl Charge {
    pub fn shard(job: &ScopedJob, at: u32) -> Option<Self> {
        let d = job.draft();
        let items = d.workload.dataset_items;
        let start = at.checked_mul(d.shard_size)?;
        let length = items.checked_sub(start)?.min(d.shard_size);
        let full = items.min(d.shard_size).checked_mul(d.rollouts_per_prompt)?;
        let actual = length.checked_mul(d.rollouts_per_prompt)?;
        if actual == 0 {
            return None;
        }
        let writer_ncu = d.ncu_per_shard;
        let scores_ncu = 2.0 * scoring_price(writer_ncu, full, most_to_score(actual));
        (scores_ncu > 0.0 && (writer_ncu + scores_ncu).is_finite()).then_some(Self {
            writer_ncu,
            scores_ncu,
        })
    }
    pub fn total(self) -> f64 {
        self.writer_ncu + self.scores_ncu
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Assessment {
    Eligible { charge: Charge },
    AuditorsUnavailable,
    InsufficientFunds,
    ExposureLimit,
    ConcurrentLimit,
}
