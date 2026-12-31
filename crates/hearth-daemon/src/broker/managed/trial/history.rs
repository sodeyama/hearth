use super::super::attempt::Attempt;
use super::*;
use hearth_client::managed::{Ending, Handback, Surrender};

pub(in crate::broker::managed) fn prior_return(
    db: &Connection,
    order: &str,
    slot: &str,
    last: u32,
    now: i64,
) -> Result<()> {
    let (n, highest): (u32, u32) = db.query_row(
        "SELECT COUNT(*),COALESCE(MAX(attempt),0) FROM managed_attempts WHERE slot=?1",
        [slot],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if n != last || highest != last {
        return Err(inconsistent());
    }
    if last == 0 {
        return Ok(());
    }
    let (reference, raw, returned): (String, Vec<u8>, i64) = db
        .query_row(
            "SELECT m.reference,m.release,m.returned_ms FROM managed_attempts m
        WHERE m.slot=?1 AND m.attempt=?2 AND m.approval=?3 AND m.state='surrendered'
          AND m.returned_ms<=?4 AND length(m.release) BETWEEN 1 AND ?5
          AND NOT EXISTS(SELECT 1 FROM managed_starts WHERE lease=m.lease)
          AND NOT EXISTS(SELECT 1 FROM managed_receipts WHERE slot=m.slot)",
            params![slot, last, order, now, document::LIMIT as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(inconsistent)?;
    let a = Attempt::read(db, &reference).map_err(|e| match e {
        BrokerError::Unauthorized(_) => inconsistent(),
        other => other,
    })?;
    let (proof, surrender): (Signed<Handback>, Signed<Surrender>) =
        serde_json::from_slice(&raw).map_err(|_| inconsistent())?;
    let pin = &a.permission.policy.host;
    if proof.body.ending != Ending::NoStart
        || serde_json::to_vec(&(&proof, &surrender)).map_err(|_| inconsistent())? != raw
        || !surrender.gives_up(pin, &a.request, &a.decision, &proof, returned)
    {
        return Err(inconsistent());
    }
    Ok(())
}

pub(super) fn validate_retries(
    db: &Connection,
    job: &str,
    order: &str,
    limit: u32,
    now: i64,
) -> Result<()> {
    let mut q = db.prepare(
        "SELECT s.slot,s.attempt FROM managed_slots s
         WHERE s.job=?1 AND s.state='open' AND s.attempt<?2
           AND (s.attempt>0 OR EXISTS(SELECT 1 FROM managed_attempts m WHERE m.slot=s.slot))",
    )?;
    let mut rows = q.query(params![job, limit])?;
    while let Some(row) = rows.next()? {
        let slot: String = row.get(0)?;
        prior_return(db, order, &slot, row.get(1)?, now)?;
    }
    Ok(())
}
