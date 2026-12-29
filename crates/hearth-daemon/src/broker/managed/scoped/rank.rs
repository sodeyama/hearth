use super::screen::Live;
use super::*;
use std::cmp::Ordering;

struct Rank {
    index: usize,
    local: bool,
    debt: f64,
    domain: String,
    priority: f64,
    registered: i64,
    job: String,
}

impl Rank {
    fn order(&self, other: &Self) -> Ordering {
        other
            .local
            .cmp(&self.local)
            .then_with(|| other.debt.total_cmp(&self.debt))
            .then_with(|| self.domain.cmp(&other.domain))
            .then_with(|| other.priority.total_cmp(&self.priority))
            .then_with(|| self.registered.cmp(&other.registered))
            .then_with(|| self.job.cmp(&other.job))
            .then_with(|| self.index.cmp(&other.index))
    }
}

impl Broker {
    fn rank(&self, home: &Broker, x: &ScopedOffer<'_>, v: &Live<'_>, index: usize) -> Result<Rank> {
        let (h, p) = (v.pair.home, v.pair.provider);
        let local = std::ptr::eq(h, p);
        let at = chrono::DateTime::from_timestamp_millis(v.now).ok_or_else(denied)?;
        let domain = &home.config.domain;
        let debt = if local {
            0.0
        } else {
            store::borrowed::credit(p, domain)?.max_quote(0.0)?
        };
        let limits = &self.config.policy;
        let other = &home.config.policy;
        if !self.spare(p, x.provision)?
            || super::pick::available(
                v,
                &x.route.willing.body.writer.member,
                limits.max_failed_attempts.min(other.max_failed_attempts),
                limits
                    .failures_per_worker()
                    .min(other.failures_per_worker()),
            )?
            .is_none()
        {
            return Err(denied());
        }
        let member = require_member(h, &v.row.file.requester().member)?;
        let age = (v.now - v.row.at) / 1000;
        let priority = home.ledger.balance(&member.account, at)
            + age as f64 / 3600.0 * other.aging_ncu_per_hour;
        if !priority.is_finite() {
            return Err(denied());
        }
        Ok(Rank {
            index,
            local,
            debt,
            domain: domain.clone(),
            priority,
            registered: v.row.at,
            job: x.job.to_owned(),
        })
    }

    pub fn preferred_scoped(
        &self,
        candidates: &[(&Broker, &ScopedOffer<'_>)],
    ) -> Result<Option<usize>> {
        if candidates.len() > 32 {
            return Err(denied());
        }
        let Some((_, initial)) = candidates.first() else {
            return Ok(None);
        };
        let writer = &initial.route.willing.body.writer;
        if candidates
            .iter()
            .any(|(_, x)| x.route.willing.body.writer != *writer)
        {
            return Err(denied());
        }
        let mut all = Vec::new();
        for (index, (home, x)) in candidates.iter().enumerate() {
            let order = self.with_active(
                home,
                x,
                || Utc::now().timestamp_millis(),
                |v| Ok((self.rank(home, x, v, index)?, v.expires)),
            );
            match order {
                Ok(r) => all.push(r),
                Err(BrokerError::Unauthorized(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(all.iter().min_by(|a, b| a.order(b)).map(|r| r.index))
    }
}
