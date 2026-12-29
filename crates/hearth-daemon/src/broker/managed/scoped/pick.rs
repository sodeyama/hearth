use super::*;
use super::{
    history::{prior, retain, validate},
    screen::Live,
};
use hearth_client::scoped::{Bid, Choice, Limits, Selection};

fn available(v: &Live<'_>, writer: &str, total: u32, limit: u32) -> Result<Option<(u32, u32)>> {
    let s = &v.row;
    let since = v
        .now
        .saturating_sub(crate::broker::COOL_DOWN.num_milliseconds());
    let db = v.pair.home;
    if db.query_row(
        "SELECT COUNT(*) FROM scoped_choices
        WHERE job=?1 AND writer=?2 AND returned_ms>?3",
        params![s.job.id(), writer, since],
        |r| r.get::<_, i64>(0),
    )? >= i64::from(limit)
    {
        return Ok(None);
    }
    let mut q = db.prepare(
        "SELECT shard,SUM(attempts),MAX(last),SUM(held),SUM(MIN(attempts,?4)),SUM(recent)
        FROM (SELECT shard,writer,COUNT(*) AS attempts,MAX(attempt) AS last,
            SUM(returned_ms IS NULL OR EXISTS (
                SELECT 1 FROM scoped_samples s WHERE s.choice=scoped_choices.reference
            )) AS held,
            SUM(CASE WHEN writer=?2 AND returned_ms>?3 THEN 1 ELSE 0 END) AS recent
            FROM scoped_choices WHERE job=?1 GROUP BY shard,writer)
        GROUP BY shard ORDER BY shard",
    )?;
    let mut rows = q.query(params![s.job.id(), writer, since, limit])?;
    let mut first = 0u32;
    let mut retry = None;
    while let Some(row) = rows.next()? {
        let shard: u32 = row.get(0)?;
        if shard > first {
            break;
        }
        let count: u32 = row.get(1)?;
        let failures: u32 = row.get(4)?;
        if row.get::<_, u32>(2)? != count {
            return Err(denied());
        }
        if failures < total && row.get::<_, u32>(3)? == 0 && row.get::<_, u32>(5)? < 2 {
            let key = (failures, shard, count);
            retry = Some(retry.map_or(key, |old| std::cmp::min(old, key)));
        }
        first = first.checked_add(1).ok_or_else(denied)?;
    }
    if first < s.job.draft().quote.shards {
        return Ok(Some((first, 1)));
    }
    let Some((_, shard, count)) = retry else {
        return Ok(None);
    };
    let mut q = db.prepare(
        "SELECT bid_reference,returned_ms FROM scoped_choices WHERE job=?1 AND shard=?2 ORDER BY attempt",
    )?;
    let mut attempts = q.query(params![s.job.id(), shard])?;
    while let Some(row) = attempts.next()? {
        let old = prior(db, s, &row.get::<_, String>(0)?)?.ok_or_else(denied)?;
        if old.returned.is_none_or(|r| r.body.issued > v.now) || row.get::<_, i64>(1)? > v.now {
            return Err(denied());
        }
    }
    Ok(Some((shard, count.checked_add(1).ok_or_else(denied)?)))
}

impl Broker {
    pub(super) fn open_shard(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        v: &Live<'_>,
    ) -> Result<Option<(u32, u32)>> {
        let a = &home.config.policy;
        let b = &self.config.policy;
        let limit = a.failures_per_worker().min(b.failures_per_worker());
        let cap = a.max_failed_attempts.min(b.max_failed_attempts);
        available(v, &x.route.willing.body.writer.member, cap, limit)
    }

    pub fn choose_scoped(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        bid: &Signed<Bid>,
    ) -> Result<Option<Selection>> {
        self.choose_under(home, x, bid, None)
    }

    pub(in crate::broker::managed) fn choose_under(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        bid: &Signed<Bid>,
        terms: Option<&Limits>,
    ) -> Result<Option<Selection>> {
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                let until = v.limit_deadline(x, terms)?.min(bid.body.expires);
                let held = provider::reservation(
                    v.pair.provider,
                    &bid.body.reference(),
                    &x.route.willing.body.writer.guild.key,
                )?;
                if held.binding.body.terms != terms.map(Limits::references)
                    || terms
                        .is_some_and(|c| !held.binding.body.permits_terms(&bid.body, x.route, c))
                {
                    return Err(denied());
                }
                if let Some(old) = validate(v, x, bid)? {
                    let deadline = old.choice.body.expires.min(until);
                    return Ok((Some(old), deadline));
                }
                let a = &home.config.policy;
                let b = &self.config.policy;
                let Some((shard, attempt)) = self.open_shard(home, x, v)? else {
                    return Ok((None, until));
                };
                let lease = i64::from(a.lease_secs.min(b.lease_secs)) * 1000;
                let expires = until.min(v.now.saturating_add(lease));
                let choice = Choice {
                    stage: v.row.file.stage.body.reference(),
                    bid: bid.body.reference(),
                    job: v.row.job.id().into(),
                    shard,
                    attempt,
                    lease: crate::random_id()?,
                    issued: v.now,
                    expires,
                }
                .sign(home.control_key.as_ref().ok_or_else(denied)?)
                .map_err(|_| denied())?;
                let result = Selection {
                    route: x.route.clone(),
                    bid: bid.clone(),
                    choice,
                };
                retain(v, &result)?;
                Ok((Some(result), expires))
            },
        )
    }

    pub fn current_scoped(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        selection: &Selection,
    ) -> bool {
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                let prior = validate(v, x, &selection.bid)?;
                Ok((
                    prior.as_ref() == Some(selection),
                    selection.choice.body.expires,
                ))
            },
        )
        .unwrap_or(false)
    }
}
