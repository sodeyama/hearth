use super::attempt::Attempt;
use super::*;
use hearth_client::managed::StartReport;

impl Broker {
    pub fn note_start(&self, report: &StartReport) -> Result<bool> {
        self.start_at(report, || chrono::Utc::now().timestamp_millis())
    }

    pub(super) fn start_at(
        &self,
        report: &StartReport,
        mut clock: impl FnMut() -> i64,
    ) -> Result<bool> {
        self.transact(|db| {
            let a = Attempt::read(db, &report.claim.body.grant)?;
            let run = a.run();
            self.provisioned(db, &run.policy.host.owner)?;
            if let Some((old, _)) = stored(db, &a)? {
                return if old == *report {
                    Ok(false)
                } else {
                    Err(denied())
                };
            }
            let first = clock();
            let device = self.live(db, run.plan, run.policy, run.request, run.reply, || first)?;
            let now = clock();
            if now < first
                || !device.fresh(now / 1000)
                || !report.verifies(&run, now)
                || now >= a.award()?.permit.body.expires
            {
                return Err(denied());
            }
            insert(db, &a, report, now)?;
            a.check_saved_assignment(db)?;
            let end = clock();
            if end < now || !device.fresh(end / 1000) || end >= a.award()?.permit.body.expires {
                return Err(denied());
            }
            Ok(true)
        })
    }
}

fn from_receipt(db: &Connection, a: &Attempt) -> Result<Option<(StartReport, i64)>> {
    use hearth_client::managed::{Accepted, WritingProof};
    let award = a.award()?;
    let sql = "SELECT r.proof,r.receipt,r.accepted_ms,r.delivery,m.release,
        CASE WHEN length(r.draw)<=?3 THEN r.draw END AS draw,w.hours,w.legacy_draw,w.draw_signature
        FROM managed_attempts m LEFT JOIN managed_receipts r
        ON m.lease=r.lease AND m.slot=r.slot AND r.accepted_ms=m.returned_ms
        LEFT JOIN managed_audit_windows w ON w.slot=r.slot AND w.accepted_ms=r.accepted_ms
        WHERE m.lease=?1 AND m.slot=?2 AND m.state='accepted'";
    let row = db
        .query_row(
            sql,
            params![
                award.grant.body.lease,
                award.task.slot,
                receipt::max_draw_bytes()
            ],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                    receipt::Selection::read(r)?,
                ))
            },
        )
        .optional()?;
    let Some((proof, receipt, at, delivery, release, draw)) = row else {
        return Ok(None);
    };
    let proof: WritingProof = serde_json::from_slice(&proof).map_err(|_| denied())?;
    let ack: hearth_client::document::Signed<Accepted> =
        serde_json::from_slice(&receipt).map_err(|_| denied())?;
    if at != ack.body.accepted
        || delivery != proof.reference()
        || serde_json::to_vec(&proof.handback).map_err(|_| denied())? != release
    {
        return Err(denied());
    }
    let start = a.run().accepted_start(&proof, &ack).ok_or_else(denied)?;
    draw.verify(
        &a.permission.policy.host.owner.guild.key,
        &award.task.slot,
        &ack.body,
    )?;
    Ok(Some((start, at)))
}

pub(super) fn stored(db: &Connection, a: &Attempt) -> Result<Option<(StartReport, i64)>> {
    let award = a.award()?;
    let row = db
        .query_row(
            "SELECT started_ms,recorded_ms,events FROM managed_starts WHERE lease=?1",
            [&award.grant.body.lease],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            },
        )
        .optional()?;
    let receipt = from_receipt(db, a)?;
    let Some((started, at, raw)) = row else {
        return Ok(receipt);
    };
    let value: StartReport = serde_json::from_slice(&raw).map_err(|_| denied())?;
    if value.started.body.observed != started
        || receipt.is_some_and(|(expected, accepted)| value != expected || at > accepted)
        || at >= award.permit.body.expires
        || !value.verifies(&a.run(), at)
    {
        return Err(denied());
    }
    Ok(Some((value, at)))
}

pub(super) fn remember(db: &Connection, a: &Attempt, report: &StartReport, at: i64) -> Result<i64> {
    if let Some((old, previous)) = stored(db, a)? {
        return if previous <= at && old == *report {
            Ok(previous)
        } else {
            Err(denied())
        };
    }
    insert(db, a, report, at)?;
    Ok(at)
}

fn insert(db: &Connection, a: &Attempt, report: &StartReport, at: i64) -> Result<()> {
    let raw = serde_json::to_vec(report).map_err(|_| denied())?;
    let args = params![
        a.award()?.grant.body.lease,
        report.started.body.observed,
        at,
        raw
    ];
    stored_one(db.execute(
        "INSERT INTO managed_starts(lease,started_ms,recorded_ms,events)
        VALUES (?1,?2,?3,?4)",
        args,
    )?)?;
    let sql = "SELECT EXISTS(SELECT 1 FROM managed_starts
        WHERE lease=?1 AND started_ms=?2 AND recorded_ms=?3 AND events=?4)";
    if !db.query_row(sql, args, |r| r.get::<_, bool>(0))? {
        return Err(inconsistent());
    }
    Ok(())
}
