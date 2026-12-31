use super::*;
use crate::setup::{schema::Role, settings::Profile};
use std::collections::BTreeMap;

const DAY: i64 = 86_400_000;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approved {
    revision: u32,
    offset: i16,
    limits: BTreeMap<String, i64>,
}

fn identity(p: &Profile) -> Result<String> {
    Ok(hearth_client::auth::sha256_hex(encode(p)?.as_bytes()))
}

fn minimum(set: &Approved) -> Option<i64> {
    set.limits.values().copied().min()
}

fn midnight(at: Sample, offset: i16) -> Result<i64> {
    let difference = i64::from(offset) * 60_000;
    let shift = at
        .unix_ms
        .checked_add(difference)
        .ok_or(Fault::Unavailable)?;
    let elapsed = shift.rem_euclid(DAY);
    let error = i64::from(at.error_ms);
    if at.unix_ms <= error || elapsed < error || elapsed + error >= DAY {
        return Err(Fault::Unavailable);
    }
    Ok(at.unix_ms - elapsed)
}

struct Ledger {
    current: Option<Approved>,
    day: Option<i64>,
    cap: Option<i64>,
}

fn read(db: &Connection) -> Result<Ledger> {
    let (raw, day, cap) = db.query_row(
        "SELECT roster,day,cap FROM accounting WHERE singleton=1",
        [],
        |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<i64>>(2)?,
            ))
        },
    )?;
    let current = raw.as_deref().map(decode::<Approved>).transpose()?;
    if current.as_ref().is_some_and(|s| {
        s.revision == 0
            || !(-720..=840).contains(&s.offset)
            || s.limits.values().any(|x| !(0..=DAY).contains(x))
            || minimum(s).is_some_and(|m| cap.is_none_or(|c| c > m))
    }) || (current.is_none() && day.is_some())
        || day.is_some() != cap.is_some()
    {
        return Err(Fault::InvalidResponse);
    }
    Ok(Ledger { current, day, cap })
}

impl Ledger {
    fn floor(&self, today: i64) -> Result<Option<i64>> {
        match self.day {
            None => Ok(None),
            Some(day) if day == today => Ok(self.cap),
            Some(day) if day < today && day.rem_euclid(DAY) == today.rem_euclid(DAY) => {
                Ok(self.current.as_ref().and_then(minimum))
            }
            _ => Err(Fault::Unavailable),
        }
    }
}

impl Book {
    pub fn approve_pool_profiles(
        &mut self,
        authority: &impl Enforcer,
        previous: u32,
        offset: i16,
        profiles: &[&Profile],
        at: Sample,
    ) -> Result<u32> {
        if authority.exclusive_pool() != Some(self.pool)
            || authority.host_directory().canonicalize()? != self.root
            || !(-720..=840).contains(&offset)
        {
            return Err(Fault::Unavailable);
        }
        let today = midnight(at, offset)?;
        let revision = previous.checked_add(1).ok_or(Fault::Conflict)?;
        let mut limits = BTreeMap::new();
        for p in profiles {
            p.validate()?;
            if !p.roles.contains(&Role::Worker)
                || p.get("worker.schedule").as_array().is_none_or(|rows| {
                    rows.iter()
                        .any(|w| w["utc_offset_minutes"].as_i64() != Some(i64::from(offset)))
                })
            {
                return Err(Fault::Unavailable);
            }
            let minutes = p
                .get("worker.daily_minutes")
                .as_i64()
                .ok_or(Fault::Unavailable)?;
            limits.insert(identity(p)?, minutes * 60_000);
        }
        let roster = Approved {
            revision,
            offset,
            limits,
        };
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        schedule::enabled(&tx, self.pool)?;
        let old = read(&tx)?;
        if old.current.as_ref().map_or(0, |r| r.revision) != previous
            || old.current.as_ref().is_some_and(|r| r.offset != offset)
        {
            return Err(Fault::Conflict);
        }
        let floor = old.floor(today)?.into_iter().chain(minimum(&roster)).min();
        if tx.execute(
            "UPDATE accounting SET day=?1,cap=?2,roster=?3,observed=?4
            WHERE singleton=1 AND observed<=?4",
            params![floor.map(|_| today), floor, encode(&roster)?, at.unix_ms],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(revision)
    }

    pub fn pool_profile_revision(&self) -> Result<u32> {
        Ok(read(&self.db)?.current.map_or(0, |s| s.revision))
    }
}

pub(super) fn allowance(db: &Connection, profile: &Profile, at: Sample, day: i64) -> Result<i64> {
    let saved = read(db)?;
    let set = saved.current.as_ref().ok_or(Fault::Unavailable)?;
    let cap = saved.floor(day)?.ok_or(Fault::Unavailable)?;
    if cap <= 0 || midnight(at, set.offset)? != day || !set.limits.contains_key(&identity(profile)?)
    {
        return Err(Fault::Unavailable);
    }
    if db.execute(
        "UPDATE accounting SET day=?1,cap=?2 WHERE singleton=1",
        params![day, cap],
    )? != 1
    {
        return Err(Fault::Conflict);
    }
    Ok(cap)
}
