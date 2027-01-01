use super::super::{attempt::Attempt, retire::verify_return};
use super::*;
use hearth_client::managed::{Handback, Order, Surrender};

pub(in crate::broker::managed) fn prior_return(
    db: &Connection,
    order: &Order,
    slot: &str,
    last: u32,
    now: i64,
) -> Result<()> {
    let receipt: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM managed_receipts WHERE slot=?1)",
        [slot],
        |row| row.get(0),
    )?;
    if receipt {
        return Err(inconsistent());
    }
    let mut q = db.prepare_cached(
        "SELECT m.reference, m.state, m.returned_ms,
                CASE WHEN length(m.release) BETWEEN 1 AND ?2 THEN m.release END,
                o.recorded_ms, o.retired_ms
         FROM managed_attempts m LEFT JOIN managed_orders o ON o.reference=m.approval
         WHERE m.slot=?1 ORDER BY m.attempt",
    )?;
    let mut rows = q.query(params![slot, document::LIMIT as i64])?;
    let mut previous = None;
    for n in 1..=last {
        let r = rows.next()?.ok_or_else(inconsistent)?;
        let at = r.get::<_, Option<i64>>(2)?.ok_or_else(inconsistent)?;
        let raw = r.get::<_, Option<Vec<u8>>>(3)?.ok_or_else(inconsistent)?;
        let a = Attempt::read(db, &r.get::<_, String>(0)?).map_err(broken)?;
        let g = &a.award()?.grant.body;
        let original = &a.entry.plan.order.body;
        let retired: Option<i64> = r.get(5)?;
        let (proof, surrender): (Signed<Handback>, Option<Signed<Surrender>>) =
            serde_json::from_slice(&raw).map_err(|_| inconsistent())?;
        let state = if surrender.is_some() {
            "surrendered"
        } else {
            "expired"
        };
        if n != g.attempt
            || at > now
            || previous.is_some_and(|returned| g.issued < returned)
            || g.issued < r.get::<_, i64>(4)?
            || original.job != order.job
            || original.is_isolated() != order.is_isolated()
            || (original != order
                && (order.is_isolated()
                    || original.generation >= order.generation
                    || retired.is_none_or(|time| time < at)))
            || r.get::<_, String>(1)? != state
            || serde_json::to_vec(&(&proof, &surrender)).map_err(|_| inconsistent())? != raw
        {
            return Err(inconsistent());
        }
        verify_return(db, &a, &proof, surrender.as_ref(), at).map_err(broken)?;
        previous = Some(at);
    }
    if rows.next()?.is_some() {
        return Err(inconsistent());
    }
    Ok(())
}

fn broken(e: BrokerError) -> BrokerError {
    match e {
        BrokerError::Unauthorized(_) => inconsistent(),
        other => other,
    }
}

pub(super) fn validate_retries(db: &Connection, order: &Order, limit: u32, now: i64) -> Result<()> {
    let mut q = db.prepare(
        "SELECT s.slot,s.attempt FROM managed_slots s
         WHERE s.job=?1 AND s.state='open' AND s.attempt<?2
           AND (s.attempt>0 OR EXISTS(SELECT 1 FROM managed_attempts m WHERE m.slot=s.slot))",
    )?;
    let mut rows = q.query(params![order.job, limit])?;
    while let Some(row) = rows.next()? {
        let slot: String = row.get(0)?;
        prior_return(db, order, &slot, row.get(1)?, now)?;
    }
    Ok(())
}
