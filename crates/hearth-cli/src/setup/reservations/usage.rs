use super::*;
use crate::setup::settings::{Hours, Profile};

const DAY: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub day_start_ms: i64,
    pub charged_ms: i64,
    pub until_ms: i64,
}

impl Book {
    pub fn worker_time(
        &mut self,
        profile: &Profile,
        at: Sample,
        active: Option<&Reservation>,
    ) -> Result<Usage> {
        self.checked_time(profile, at, active, None)
    }

    pub(super) fn checked_time(
        &mut self,
        profile: &Profile,
        at: Sample,
        active: Option<&Reservation>,
        target: Option<&Target>,
    ) -> Result<Usage> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let decision = record(&tx, self.pool, profile, at, active).and_then(|usage| {
            if let Some(t) = target
                && (active != Some(&t.reservation) || release::target(&tx, &t.reservation)? != *t)
            {
                return Err(Fault::Conflict);
            }
            Ok(usage)
        });
        tx.commit()?;
        decision
    }
}

pub(super) fn record(
    db: &Connection,
    pool: Pool,
    profile: &Profile,
    at: Sample,
    active: Option<&Reservation>,
) -> Result<Usage> {
    let changed = db.execute(
        "UPDATE accounting SET observed=?1 WHERE singleton=1 AND observed<=?1",
        [at.unix_ms],
    )?;
    if changed != 1 || at.unix_ms <= 0 {
        return Err(Fault::Unavailable);
    }
    measure(db, pool, profile, at, active)
}

fn measure(
    db: &Connection,
    pool: Pool,
    profile: &Profile,
    at: Sample,
    active: Option<&Reservation>,
) -> Result<Usage> {
    let Hours {
        day_start_ms,
        window_end_ms,
        allowance_ms,
    } = profile.worker_hours(at).ok_or(Fault::Unavailable)?;
    let earliest = at.unix_ms - i64::from(at.error_ms);
    let latest = at.unix_ms + i64::from(at.error_ms);
    let (previous, cap): (Option<i64>, Option<i64>) = db.query_row(
        "SELECT day,cap FROM accounting WHERE singleton=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let limit = match (previous, cap) {
        (None, None) => allowance_ms,
        (Some(start), Some(max)) if start == day_start_ms => allowance_ms.min(max),
        (Some(start), Some(_))
            if start
                .checked_add(DAY)
                .is_some_and(|end| end <= day_start_ms) =>
        {
            allowance_ms
        }
        _ => return Err(Fault::Unavailable),
    };
    let zone_change = previous.is_some_and(|p| p.rem_euclid(DAY) != day_start_ms.rem_euclid(DAY));
    let scheduled = schedule::enabled(db, pool)?;
    if scheduled
        && let Some(r) = active
        && !schedule::check(db, r, None)?.is_some_and(|stamp| stamp.permits(r, at))
    {
        return Err(Fault::Unavailable);
    }
    let mut q=db.prepare(if scheduled{
        "SELECT ticket,epoch,terms,retired=0,cancelled=1 AND retired=0 FROM bookings"
    }else{
        "SELECT ticket,epoch,terms,returned IS NULL,exit IS NOT NULL AND returned IS NULL FROM holds"
    })?;
    let mut rows = q.query([])?;
    let mut charged_ms = 0i64;
    let mut seen = None;
    while let Some(row) = rows.next()? {
        let ticket: Id = row.get(0)?;
        let epoch: i64 = row.get(1)?;
        let r: Reservation = decode(&row.get::<_, String>(2)?)?;
        if ticket != r.ticket
            || epoch != r.epoch
            || r.pool != pool
            || r.begins_ms <= 0
            || r.begins_ms >= r.ends_ms
            || r.begins_ms > latest
            || row.get::<_, bool>(4)?
            || zone_change && r.ends_ms > earliest - DAY
        {
            return Err(Fault::Unavailable);
        }
        if row.get::<_, bool>(3)?
            && (seen.replace(r).is_some()
                || active != Some(&r)
                || r.begins_ms > earliest
                || r.ends_ms <= latest
                || r.begins_ms < day_start_ms
                || r.ends_ms > window_end_ms
                || profile
                    .worker_hours(Sample {
                        unix_ms: r.begins_ms,
                        error_ms: 0,
                        ..at
                    })
                    .is_none_or(|h| h.window_end_ms < r.ends_ms))
        {
            return Err(Fault::Unavailable);
        }
        let charge = (r.ends_ms.min(day_start_ms + DAY) - r.begins_ms.max(day_start_ms)).max(0);
        charged_ms = charged_ms.checked_add(charge).ok_or(Fault::Unavailable)?;
    }
    db.execute(
        "UPDATE accounting SET day=?1,cap=?2 WHERE singleton=1",
        params![day_start_ms, limit],
    )?;
    if active != seen.as_ref() || charged_ms > limit {
        return Err(Fault::Unavailable);
    }
    if scheduled
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM holds h LEFT JOIN bookings b ON h.ticket=b.ticket
          WHERE b.terms IS NULL OR b.terms<>h.terms OR b.epoch<>h.epoch
            OR (h.returned IS NULL AND (b.retired<>0 OR h.exit IS NOT NULL))
            OR (h.returned IS NOT NULL AND (b.retired<>1 OR b.receipt IS NOT h.returned)))",
            [],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Err(Fault::Unavailable);
    }
    let until_ms = active.map_or_else(
        || window_end_ms.min(earliest + (limit - charged_ms)),
        |r| r.ends_ms,
    );
    if latest >= until_ms {
        return Err(Fault::Unavailable);
    }
    Ok(Usage {
        day_start_ms,
        charged_ms,
        until_ms,
    })
}
