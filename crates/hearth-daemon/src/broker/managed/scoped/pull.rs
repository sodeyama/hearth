use super::fund::BudgetStep::{Approved, Blocked};
use super::*;
use hearth_client::scoped::{Assessment, Bid, Committed, Limits, Selection};

#[derive(Debug, PartialEq)]
pub enum ScopedPull {
    Waiting,
    Reserved {
        bid: Signed<Bid>,
    },
    Deferred {
        choice: Box<Selection>,
        reason: Option<Assessment>,
    },
    Committed {
        choice: Box<Selection>,
        budget: Box<Committed>,
    },
}

impl Broker {
    pub fn pull_scoped_trial(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        terms: &Limits,
    ) -> Result<ScopedPull> {
        let Some(bid) = self.offer_for_shard(home, x, terms)? else {
            return Ok(ScopedPull::Waiting);
        };
        let Some(selection) = self.choose_under(home, x, &bid, Some(terms))? else {
            return Ok(ScopedPull::Reserved { bid });
        };
        let choice = Box::new(selection);
        let hold = match self.prepare_step(home, x, &choice, terms)? {
            Approved(value) => value,
            Blocked(reason) => return self.describe_deferral(home, x, choice, terms, reason),
        };
        let stamp = match self.commit_step(home, x, &choice, &hold)? {
            Approved(value) => value,
            Blocked(reason) => return self.describe_deferral(home, x, choice, terms, reason),
        };
        Ok(ScopedPull::Committed {
            choice,
            budget: Box::new(stamp),
        })
    }

    pub(in crate::broker::managed) fn describe_deferral(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        choice: Box<Selection>,
        terms: &Limits,
        earlier: Assessment,
    ) -> Result<ScopedPull> {
        let current = self.assess_scoped(home, x, &choice, terms)?;
        let reason = (current == earlier && !matches!(current, Assessment::Eligible { .. }))
            .then_some(current);
        Ok(ScopedPull::Deferred { choice, reason })
    }
}
