use super::*;
use super::{history::prior, provider::reservation, risk::Position, screen::Live};
use hearth_client::scoped::{Charge, Committed, Limits, Preparation, Selection};
use hearth_core::PeerCredit;

pub(super) struct Totals {
    pub reserved: f64,
    pub requests: Position,
    pub offers: Position,
}

fn requester(
    v: &Live<'_>,
    s: &Selection,
    caps: &Limits,
    out: &mut Totals,
) -> Result<Option<Committed>> {
    let db = v.pair.home;
    let who = &s.route.willing.body;
    let mut held = PeerCredit {
        held_ncu: out.reserved,
        ..PeerCredit::default()
    };
    let mut original = None;
    let mut stmt=db.prepare("SELECT k.proof,c.job,c.bid_reference FROM scoped_commitments k
        JOIN scoped_choices c ON c.reference=k.choice WHERE c.returned_ms IS NULL ORDER BY k.choice")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let stamp: Committed = decode(&r.get::<_, Vec<u8>>(0)?).map_err(|_| denied())?;
        let file = saved(db, &r.get::<_, String>(1)?)?.ok_or_else(denied)?;
        let old = prior(db, &file, &r.get::<_, String>(2)?)?.ok_or_else(denied)?;
        let past = &old.selection;
        let from = &past.route.willing.body;
        let at = stamp.commitment.body.issued;
        let amount = Charge::shard(&file.job, past.choice.body.shard).ok_or_else(denied)?;
        if old.returned.is_some()
            || from.requester.guild != who.requester.guild
            || at > v.now
            || !stamp.matches_choice(past, amount, at)
        {
            return Err(denied());
        }
        if past.choice == s.choice {
            if past != s || &stamp.preparation.limits != caps || original.is_some() {
                return Err(denied());
            }
            original = Some(stamp);
            continue;
        }
        if from.requester.member == who.requester.member {
            let before = held.held_ncu;
            held.count_held(amount.total());
            if !held.held_ncu.is_finite() || held.held_ncu <= before {
                return Err(denied());
            }
        }
        if from.writer.guild.domain == who.writer.guild.domain {
            out.requests
                .count(&stamp.preparation.limits.home.body, amount.writer_ncu)?;
        }
    }
    out.reserved = held.held_ncu;
    Ok(original)
}

fn provider(
    v: &Live<'_>,
    s: &Selection,
    caps: &Limits,
    out: &mut Totals,
) -> Result<Option<Preparation>> {
    let db = v.pair.provider;
    let who = &s.route.willing.body;
    let mut original = None;
    let mut stmt = db.prepare(
        "SELECT k.bid,k.choice,k.selection,k.proof FROM scoped_preparations k
        JOIN scoped_bids b ON b.reference=k.bid WHERE b.returned_ms IS NULL ORDER BY k.choice",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let bid = r.get::<_, String>(0)?;
        let chosen = r.get::<_, String>(1)?;
        let past: Selection = decode(&r.get::<_, Vec<u8>>(2)?).map_err(|_| denied())?;
        let prep: Preparation = decode(&r.get::<_, Vec<u8>>(3)?).map_err(|_| denied())?;
        let signed = &prep.pledge.body;
        let from = &past.route.willing.body;
        let record = reservation(db, &bid, &who.writer.guild.key)?;
        if from.writer.guild != who.writer.guild
            || record.bid != past.bid
            || record.release.is_some()
            || record.provision.machine.body.host.owner != from.writer
            || chosen != past.choice.body.reference()
            || signed.issued > v.now
            || !prep.matches_choice(&past, signed.charge, signed.issued)
        {
            return Err(denied());
        }
        if past.bid == s.bid {
            if &past != s
                || &prep.limits != caps
                || original.is_some()
                || Some(signed.charge) != Charge::shard(&v.row.job, s.choice.body.shard)
            {
                return Err(denied());
            }
            original = Some(prep);
            continue;
        }
        if from.requester.guild.domain == who.requester.guild.domain {
            let terms = prep.limits.provider.as_ref().unwrap_or(&prep.limits.home);
            out.offers.count(&terms.body, signed.charge.writer_ncu)?;
        }
    }
    Ok(original)
}

pub(super) fn balances(
    home: &Broker,
    p: &Broker,
    v: &Live<'_>,
    s: &Selection,
    limits: &Limits,
) -> Result<Totals> {
    let who = &s.route.willing.body;
    let a = &who.requester;
    let b = &who.writer.guild;
    let foreign = &a.guild != b;
    let terms = limits.provider.as_ref().unwrap_or(&limits.home);
    let mut out = Totals {
        reserved: store::reserved_ncu(v.pair.home, &a.member)?,
        requests: Position::requests(home, v.pair.home, &b.domain, &limits.home.body, foreign)?,
        offers: Position::supplies(p, v.pair.provider, &a.guild.domain, &terms.body, foreign)?,
    };
    let prepared = provider(v, s, limits, &mut out)?;
    let committed = requester(v, s, limits, &mut out)?;
    if committed.is_some_and(|k| prepared.as_ref() != Some(&k.preparation)) {
        return Err(denied());
    }
    Ok(out)
}
