use super::*;
use hearth_client::managed::Offer;

fn advances(next: &Offer, old: &Offer, at: i64, retired: bool) -> bool {
    next.consent_revision > old.consent_revision
        && next.local_barrier >= old.local_barrier
        && next.stop_revision >= old.stop_revision
        && next.issued >= old.issued
        && next.issued >= at
        && (!retired || next.issued > at)
}

pub(in crate::broker::managed) fn after_bids(
    db: &Connection,
    pin: &Host,
    o: &Offer,
) -> Result<bool> {
    if let Some(w) = wait::latest(db, pin)? {
        let old = &w.provision.offer.body;
        if o != old && !advances(o, old, w.answer.body.issued, false) {
            return Ok(false);
        }
    }
    let id = db
        .query_row(
            "SELECT reference FROM scoped_bids
        WHERE execution=?1 ORDER BY issued_ms DESC,rowid DESC LIMIT 1",
            [&pin.device.execution],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let Some(id) = id else { return Ok(true) };
    let old = provider::reservation(db, &id, &pin.owner.guild.key)?;
    let prior = &old.provision.offer.body;
    Ok(&old.provision.machine.body.host == pin
        && (o == prior || advances(o, prior, old.bid.body.issued, false)))
}

pub(super) fn current(db: &Connection, pin: &Host, o: &Offer) -> Result<bool> {
    if !after_bids(db, pin, o)? {
        return Ok(false);
    }
    if let Some((old, at, ended)) = consent::latest(db, pin)? {
        return Ok(advances(o, &old.offer.body, at, ended));
    }
    Ok(true)
}
