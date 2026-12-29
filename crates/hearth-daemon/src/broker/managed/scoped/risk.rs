use super::*;
use hearth_client::scoped::{Assessment, Terms};
use hearth_core::PeerCredit;

pub(super) struct Position {
    credit: PeerCredit,
    smallest: Option<f64>,
    count: u32,
    max_open: u32,
    limit: f64,
}

impl Position {
    pub(super) fn new(terms: &Terms) -> Self {
        Self {
            credit: PeerCredit::default(),
            smallest: None,
            count: 0,
            max_open: terms.max_open,
            limit: terms.exposure_ncu,
        }
    }

    pub(super) fn requests(
        home: &Broker,
        db: &Connection,
        to: &str,
        terms: &Terms,
        foreign: bool,
    ) -> Result<Self> {
        let mut pos = Self::new(terms);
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
        let mut pos = Self::new(terms);
        if foreign {
            if provider.config.peer(to).is_some() {
                return Err(denied());
            }
            if let Some(limit) = provider.peer_limits.get(to) {
                pos.limit = pos.limit.min(*limit);
            }
            pos.credit = store::borrowed::credit(db, to)?;
            pos.smallest = store::borrowed::smallest_held(db, to)?;
            pos.count=db.query_row("SELECT COUNT(*) FROM borrowed_leases WHERE peer=?1 AND state IN ('held','delivered')",
                [to],|r|r.get(0))?;
        }
        Ok(pos)
    }

    pub(super) fn count(&mut self, terms: &Terms, price: f64) -> Result<()> {
        self.credit.check_hold(price, self.smallest)?;
        self.credit.count_held(price);
        self.count = self.count.checked_add(1).ok_or_else(denied)?;
        self.max_open = self.max_open.min(terms.max_open);
        self.limit = self.limit.min(terms.exposure_ncu);
        self.smallest = Some(self.smallest.map_or(price, |n| n.min(price)));
        Ok(())
    }

    pub(super) fn refusal(&self, price: f64) -> Result<Option<Assessment>> {
        if self.count >= self.max_open {
            return Ok(Some(Assessment::ConcurrentLimit));
        }
        if self.credit.max_quote(self.limit)? < price
            || self.credit.check_hold(price, self.smallest).is_err()
        {
            return Ok(Some(Assessment::ExposureLimit));
        }
        Ok(None)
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
        let mut p = Position::new(&cap);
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
        let mut huge = Position::new(&loose);
        huge.count(&loose, 0.25).unwrap();
        assert_eq!(huge.refusal(1.0e22).unwrap(), Some(ExposureLimit));
    }
}
