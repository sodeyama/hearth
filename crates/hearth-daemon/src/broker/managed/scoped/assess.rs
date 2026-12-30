use super::*;
use super::{history::validate, screen::Live};
use chrono::DateTime;
use hearth_client::scoped::{Assessment, Charge, Limits, Selection};
use hearth_core::LedgerError;
use std::collections::HashSet;

fn enough(v: &Live<'_>, when: DateTime<Utc>, s: &Selection) -> Result<bool> {
    let d = v.row.job.draft();
    let author = &d.review.requester;
    let writer = &s.route.willing.body.writer;
    let db = v.pair.home;
    let offers = store::offers(db, when - chrono::Duration::days(1), when)?;
    let mut seen = HashSet::new();
    let mut keys = HashSet::new();
    let mut handles = HashSet::new();
    for runtime in &d.workload.runtimes {
        let Some(members) = offers
            .get(runtime)
            .and_then(|o| o.get(d.workload.primitive.as_str()))
        else {
            continue;
        };
        for (id, mem) in members {
            if *mem < d.min_vram_gb
                || !seen.insert(id)
                || id == &author.member
                || id == &writer.member
            {
                continue;
            }
            let m = require_member(db, id)?;
            if m.account.suspended || m.open_cases != 0 {
                continue;
            }
            let handle = m.identity.handle.to_ascii_lowercase();
            let key = &m.identity.public_key;
            if [author, writer].iter().any(|a| {
                &a.key == key
                    || a.member
                        .split_once('@')
                        .is_some_and(|(h, _)| handle.eq_ignore_ascii_case(h))
            }) || d.operators.iter().any(|u| &u.key == key)
                || handles.contains(&handle)
                || !keys.insert(key.clone())
            {
                continue;
            }
            handles.insert(handle);
            if handles.len() == 3 {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

impl Broker {
    pub fn assess_scoped(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        s: &Selection,
        limits: &Limits,
    ) -> Result<Assessment> {
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                if validate(v, x, &s.bid)?.as_ref() != Some(s) || !limits.covers(s, v.now) {
                    return Err(denied());
                }
                let result = self.assess_locked(home, v, s, limits)?;
                Ok((result, s.choice.body.expires.min(limits.expires())))
            },
        )
    }

    pub(super) fn assess_locked(
        &self,
        home: &Broker,
        v: &Live<'_>,
        s: &Selection,
        limits: &Limits,
    ) -> Result<Assessment> {
        let now = DateTime::from_timestamp_millis(v.now).ok_or_else(denied)?;
        let held = provider::reservation(
            v.pair.provider,
            &s.bid.body.reference(),
            &s.route.willing.body.writer.guild.key,
        )?;
        if !held
            .binding
            .body
            .permits_terms(&s.bid.body, &s.route, limits)
        {
            return Err(denied());
        }
        let author = v.row.file.requester();
        let peer = &s.route.willing.body.writer.guild;
        let foreign = &author.guild != peer;
        if foreign && !enough(v, now, s)? {
            return Ok(Assessment::AuditorsUnavailable);
        }
        let h = v.pair.home;
        let charge = Charge::shard(&v.row.job, s.choice.body.shard).ok_or_else(denied)?;
        let totals = super::held::balances(home, self, v, s, limits)?;
        let reserved = totals.reserved;
        let payer = require_member(h, &author.member)?;
        let need = if foreign {
            charge.total()
        } else {
            charge.writer_ncu
        };
        match home.ledger.check_funds(&payer.account, reserved, need, now) {
            Ok(()) => {}
            Err(LedgerError::OverdraftExceeded { .. }) => return Ok(Assessment::InsufficientFunds),
            Err(e) => return Err(e.into()),
        }
        for pos in [totals.requests, totals.offers] {
            if let Some(reason) = pos.refusal(charge.writer_ncu)? {
                return Ok(reason);
            }
        }
        Ok(Assessment::Eligible { charge })
    }
}
