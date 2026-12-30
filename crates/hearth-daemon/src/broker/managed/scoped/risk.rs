use super::*;
use hearth_client::scoped::{Assessment, Terms};
use hearth_core::{
    PeerCredit,
    ledger::window::{QuoteBlock, QuoteWindow},
};

pub(super) struct Position(QuoteWindow);

impl Position {
    fn new(terms: &Terms) -> Result<Self> {
        Ok(Self(QuoteWindow::new(
            PeerCredit::default(),
            None,
            0,
            terms.max_open,
            terms.exposure_ncu,
        )?))
    }

    pub(super) fn requests(
        home: &Broker,
        db: &Connection,
        to: &str,
        terms: &Terms,
        foreign: bool,
    ) -> Result<Self> {
        let mut pos = Self::new(terms)?;
        if foreign {
            if home.config.peer(to).is_some() {
                return Err(denied());
            }
            let mut q=db.prepare("SELECT quoted_ncu FROM leases WHERE holder=?1 AND state IN ('active','submitted') ORDER BY seq")?;
            for row in q.query_map([to], |r| r.get::<_, f64>(0))? {
                pos.count(terms, row?)?;
            }
        }
        Ok(pos)
    }

    pub(super) fn supplies(
        provider: &Broker,
        db: &Connection,
        to: &str,
        terms: &Terms,
        foreign: bool,
    ) -> Result<Self> {
        if !foreign {
            return Self::new(terms);
        }
        if provider.config.peer(to).is_some() {
            return Err(denied());
        }
        let limit = provider
            .peer_limits
            .get(to)
            .map_or(terms.exposure_ncu, |n| terms.exposure_ncu.min(*n));
        let credit = store::borrowed::credit(db, to)?;
        let smallest = store::borrowed::smallest_held(db, to)?;
        let count = db.query_row(
            "SELECT COUNT(*) FROM borrowed_leases WHERE peer=?1 AND state IN ('held','delivered')",
            [to],
            |r| r.get(0),
        )?;
        Ok(Self(QuoteWindow::new(
            credit,
            smallest,
            count,
            terms.max_open,
            limit,
        )?))
    }

    pub(super) fn count(&mut self, terms: &Terms, price: f64) -> Result<()> {
        self.0
            .count_existing(price, terms.max_open, terms.exposure_ncu)?;
        Ok(())
    }

    pub(super) fn refusal(&self, price: f64) -> Result<Option<Assessment>> {
        Ok(self.0.refusal(price)?.map(|reason| match reason {
            QuoteBlock::Concurrent => Assessment::ConcurrentLimit,
            QuoteBlock::Exposure => Assessment::ExposureLimit,
        }))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use hearth_client::{introduction::Guild, scoped::Assessment::*};

    #[test]
    fn use_the_lowest_active_cap_and_reject_quotes_that_would_lose_precision() {
        let cap = Terms {
            route: "a".repeat(64),
            issuer: Guild {
                domain: "a.example".into(),
                key: "key".into(),
            },
            max_open: 4,
            exposure_ncu: 10.0,
            issued: 1,
            expires: 2,
        };
        let mut p = Position::new(&cap).unwrap();
        p.count(
            &Terms {
                exposure_ncu: 0.3,
                ..cap.clone()
            },
            0.1,
        )
        .unwrap();
        assert_eq!(p.refusal(0.2).unwrap(), None);
        assert_eq!(p.refusal(0.2_f64.next_up()).unwrap(), Some(ExposureLimit));
        p.count(
            &Terms {
                max_open: 2,
                ..cap.clone()
            },
            0.1,
        )
        .unwrap();
        assert_eq!(p.refusal(0.01).unwrap(), Some(ConcurrentLimit));
        let loose = Terms {
            exposure_ncu: 1.0e30,
            ..cap
        };
        let mut huge = Position::new(&loose).unwrap();
        huge.count(&loose, 0.25).unwrap();
        assert_eq!(huge.refusal(1.0e22).unwrap(), Some(ExposureLimit));
    }
}
