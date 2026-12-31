use super::super::{archive::archive, attempt::Attempt, consent::Permission, live::is_held};
use super::*;
use hearth_client::managed::trial::{Delay, Distribution, Estimate, Placement};

const COUNTS: &str = "SELECT (SELECT count(*) FROM managed_slots
            WHERE job=j.job AND state='open' AND attempt<?7),
         (SELECT count(*) FROM managed_slots WHERE job=j.job),
         (SELECT count(*) FROM managed_slots WHERE job=j.job AND state='held'),
         (SELECT count(*) FROM managed_attempts WHERE approval=a.reference AND returned_ms IS NULL)
    FROM managed_orders a JOIN managed_jobs j ON j.job=a.job
    WHERE a.reference=?1 AND j.job=?2 AND j.owner=?3 AND a.retired_ms IS NULL
    AND j.closed_ms IS NULL AND a.recorded_ms<=?4 AND a.request=?5
    AND NOT EXISTS(SELECT 1 FROM managed_slots s WHERE s.job=j.job
        AND (s.shard>=?6 OR s.state='accepted'))";

impl Broker {
    pub fn trial_distribution(
        &self,
        doc: &Admission,
        receipt: &Signed<Receipt>,
        estimates: &[Estimate],
    ) -> Result<Distribution> {
        self.distribution_at(doc, receipt, estimates, || {
            chrono::Utc::now().timestamp_millis()
        })
    }

    pub(in crate::broker::managed) fn distribution_at(
        &self,
        doc: &Admission,
        receipt: &Signed<Receipt>,
        estimates: &[Estimate],
        clock: impl FnOnce() -> i64,
    ) -> Result<Distribution> {
        let i = doc.intent();
        let o = &doc.plan.order.body;
        if estimates.len() != o.offers.len()
            || !receipt.body.admitted
            || !receipt.matches(doc)
            || estimates
                .iter()
                .zip(&o.offers)
                .any(|(est, key)| est.minimum_ms == 0 || est.offer != *key)
        {
            return Err(denied());
        }
        self.transact(|db| {
            let stored = archive(db, &i.order)?;
            let job = stored.job;
            self.check_owner_job(db, &job)?;
            if stored.plan != doc.plan
                || prior(db, &i.owner, &i.request, &receipt.body.admission)?.as_ref()
                    != Some(receipt)
            {
                return Err(denied());
            }
            let (open, total, held, outstanding): (u32, u32, u32, u32) = db
                .query_row(
                    COUNTS,
                    params![
                        i.order,
                        i.job,
                        i.owner.member,
                        receipt.body.recorded_ms,
                        o.id,
                        job.shards(),
                        self.active_attempt_limit(db)?
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .ok_or_else(denied)?;
            let now = clock();
            if now < receipt.body.recorded_ms
                || total != job.shards()
                || outstanding > o.limit
                || outstanding != held
            {
                return Err(denied());
            }
            confirm_held(db, &i.order, outstanding)?;
            history::validate_retries(db, &i.job, &i.order, self.active_attempt_limit(db)?, now)?;
            let capped = store::active_leases_of(db, &i.owner.member)?
                >= self.config.policy.max_leases_per_worker;
            let deadline = o
                .expires
                .min(now.saturating_add(i64::from(self.config.policy.lease_secs) * 1000));
            let mut offers = Vec::with_capacity(o.offers.len());
            for (est, signed) in estimates.iter().zip(&doc.plan.offers) {
                let permission = queue::permission(db, &est.offer)?;
                let p = &permission.policy;
                if permission.offer != *signed || !p.allows(&job, o, signed) {
                    return Err(denied());
                }
                let busy = capacity::busy(db, &p.host)?;
                let blocked = self.offer_delay(db, &permission, now)?;
                let stop = deadline
                    .min(signed.body.expires)
                    .min(now.saturating_add(hearth_client::managed::Permit::MAX_SPAN_MS));
                let delay = if let Some(reason) = blocked {
                    reason
                } else if busy {
                    Delay::PoolBusy
                } else if open == 0 {
                    Delay::NoOpenShard
                } else if outstanding >= o.limit {
                    Delay::OrderLimit
                } else if capped {
                    Delay::OwnerBusy
                } else if i128::from(now) + i128::from(est.minimum_ms) >= i128::from(stop) {
                    Delay::TooShort
                } else {
                    Delay::AwaitingReservation
                };
                offers.push(Placement {
                    offer: est.offer.clone(),
                    occupied: busy,
                    delay,
                });
            }
            Ok(Distribution {
                order: i.order.clone(),
                observed_ms: now,
                open,
                outstanding,
                offers,
            })
        })
    }

    fn offer_delay(
        &self,
        db: &Connection,
        permission: &Permission,
        now: i64,
    ) -> Result<Option<Delay>> {
        let signed = &permission.offer.body;
        let (row, created) = match self.check_offer_with_bid_error(db, permission, inconsistent) {
            Ok(checked) => checked,
            Err(BrokerError::Unauthorized(_)) => {
                let delay = match self.verify_binding(db, &permission.policy.host) {
                    Ok((row, _)) if row.closed_through < row.stop_revision => Delay::StopRequested,
                    Ok((row, _)) if row.closed_through > row.stop_revision => {
                        return Err(inconsistent());
                    }
                    Ok((row, _)) if row.stop_revision != signed.stop_revision => {
                        Delay::IntakeClosed
                    }
                    Ok(_) | Err(BrokerError::Unauthorized(_)) => Delay::Unavailable,
                    Err(e) => return Err(e),
                };
                return Ok(Some(delay));
            }
            Err(e) => return Err(e),
        };
        let second = now.div_euclid(1000);
        if created > now || row.last_seen.is_some_and(|seen| seen > second) {
            return Err(denied());
        }
        Ok(if now >= signed.expires {
            Some(Delay::Expired)
        } else if !row.fresh(second) {
            Some(Delay::Stale)
        } else {
            None
        })
    }
}

fn confirm_held(db: &Connection, order: &str, expected: u32) -> Result<()> {
    let mut q = db.prepare(
        "SELECT reference FROM managed_attempts WHERE approval=?1 AND returned_ms IS NULL",
    )?;
    let references = q.query_map([order], |r| r.get::<_, String>(0))?;
    let mut count = 0;
    for name in references {
        let a = Attempt::read(db, &name?)?;
        let award = a.award()?;
        if award.grant.body.order != order || !is_held(db, &a.permission.policy.host, award)? {
            return Err(inconsistent());
        }
        count += 1;
    }
    if count != expected {
        return Err(inconsistent());
    }
    Ok(())
}
