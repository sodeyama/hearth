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
        let Some(hold) = self.prepare_scoped_budget(home, x, &choice, terms)? else {
            return self.defer(home, x, choice, terms);
        };
        let Some(stamp) = self.commit_scoped_budget(home, x, &choice, &hold)? else {
            return self.defer(home, x, choice, terms);
        };
        Ok(ScopedPull::Committed {
            choice,
            budget: Box::new(stamp),
        })
    }

    fn defer(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        choice: Box<Selection>,
        terms: &Limits,
    ) -> Result<ScopedPull> {
        let reason = match self.assess_scoped(home, x, &choice, terms)? {
            Assessment::Eligible { .. } => None,
            other => Some(other),
        };
        Ok(ScopedPull::Deferred { choice, reason })
    }
}
