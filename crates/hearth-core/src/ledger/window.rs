use super::{LedgerError, PeerCredit};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QuoteBlock {
    Concurrent,
    Exposure,
}

#[derive(Debug)]
pub struct QuoteWindow {
    credit: PeerCredit,
    smallest: Option<f64>,
    count: u32,
    max_open: u32,
    limit: f64,
}

impl QuoteWindow {
    pub fn new(
        credit: PeerCredit,
        smallest: Option<f64>,
        count: u32,
        max_open: u32,
        limit: f64,
    ) -> Result<Self, LedgerError> {
        credit.max_quote(limit)?;
        if max_open == 0
            || smallest.is_some() != (credit.held_ncu > 0.0)
            || smallest.is_some_and(|n| !(n > 0.0 && n <= credit.held_ncu) || count == 0)
        {
            return Err(LedgerError::InvalidParameter("invalid open commitments"));
        }
        Ok(Self {
            credit,
            smallest,
            count,
            max_open,
            limit,
        })
    }

    pub fn count_existing(
        &mut self,
        price: f64,
        max_open: u32,
        limit: f64,
    ) -> Result<(), LedgerError> {
        if max_open == 0 || !limit.is_finite() || limit < 0.0 {
            return Err(LedgerError::InvalidParameter("invalid commitment limit"));
        }
        self.credit.check_hold(price, self.smallest)?;
        let count = self
            .count
            .checked_add(1)
            .ok_or(LedgerError::InvalidParameter("too many open commitments"))?;
        self.credit.count_held(price);
        self.count = count;
        self.max_open = self.max_open.min(max_open);
        self.limit = self.limit.min(limit);
        self.smallest = Some(self.smallest.map_or(price, |n| n.min(price)));
        Ok(())
    }

    pub fn refusal(&self, price: f64) -> Result<Option<QuoteBlock>, LedgerError> {
        if self.count >= self.max_open {
            return Ok(Some(QuoteBlock::Concurrent));
        }
        if self.credit.max_quote(self.limit)? < price
            || self.credit.check_hold(price, self.smallest).is_err()
        {
            return Ok(Some(QuoteBlock::Exposure));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_exact_quotes_exhaust_the_window() {
        let mut w = QuoteWindow::new(PeerCredit::default(), None, 0, 5, 0.4).unwrap();
        for _ in 0..2 {
            assert_eq!(w.refusal(0.2).unwrap(), None);
            w.count_existing(0.2, 5, 0.4).unwrap();
        }
        assert_eq!(w.refusal(0.2).unwrap(), Some(QuoteBlock::Exposure));
        assert_eq!(
            w.refusal(f64::MIN_POSITIVE).unwrap(),
            Some(QuoteBlock::Exposure)
        );
    }

    #[test]
    fn zero_caps_allow_only_exact_repayment_and_old_holds_still_count() {
        let credit = PeerCredit {
            delivered_ncu: 0.3,
            written_off_ncu: 0.1,
            owed_ncu: 0.7,
            held_ncu: 0.3,
        };
        let mut w = QuoteWindow::new(credit, Some(0.3), 1, 4, 0.0).unwrap();
        assert_eq!(w.refusal(0.2).unwrap(), None);
        assert_eq!(
            w.refusal(0.2_f64.next_up()).unwrap(),
            Some(QuoteBlock::Exposure)
        );
        w.count_existing(0.2, 8, 3.0).unwrap();
        assert_eq!(w.refusal(0.1).unwrap(), Some(QuoteBlock::Exposure));
    }

    #[test]
    fn incoming_terms_cannot_relax_a_pinned_limit() {
        let mut w = QuoteWindow::new(PeerCredit::default(), None, 0, 9, 7.0).unwrap();
        w.count_existing(0.1, 2, 0.3).unwrap();
        assert_eq!(w.refusal(0.2).unwrap(), None);
        assert_eq!(w.refusal(0.21).unwrap(), Some(QuoteBlock::Exposure));
        w.count_existing(0.1, 7, 1.5).unwrap();
        assert_eq!(w.refusal(0.1).unwrap(), Some(QuoteBlock::Concurrent));
    }

    #[test]
    fn inconsistent_account_state_or_limits_are_rejected() {
        for limit in [f64::NAN, -0.1, f64::INFINITY] {
            assert!(QuoteWindow::new(PeerCredit::default(), None, 0, 2, limit).is_err());
        }
        let held = PeerCredit {
            held_ncu: 0.2,
            ..PeerCredit::default()
        };
        assert!(QuoteWindow::new(held, None, 1, 1, 0.2).is_err());
        assert!(QuoteWindow::new(held, Some(0.1), 0, 1, 0.2).is_err());
        assert!(QuoteWindow::new(held, Some(0.3), 1, 1, 0.2).is_err());
        assert!(QuoteWindow::new(PeerCredit::default(), None, 0, 0, 0.2).is_err());
    }

    #[test]
    fn failed_updates_leave_the_previous_window_intact() {
        let mut w = QuoteWindow::new(PeerCredit::default(), None, 0, 1, 0.3).unwrap();
        assert!(w.count_existing(f64::NAN, 0, 0.0).is_err());
        assert_eq!(w.refusal(0.3).unwrap(), None);
        assert_eq!(
            w.refusal(f64::INFINITY).unwrap(),
            Some(QuoteBlock::Exposure)
        );
        let mut full =
            QuoteWindow::new(PeerCredit::default(), None, u32::MAX, u32::MAX, 0.3).unwrap();
        assert!(full.count_existing(0.1, 1, 0.0).is_err());
        assert_eq!(full.credit.held_ncu, 0.0);
    }
}
