use super::archive::archive;
use super::*;
use hearth_client::{
    device::Target,
    document::Signed,
    managed::{Award, Ending, Handback, Surrender, view::*},
};
use hearth_core::names::is_lower_hex;

impl Broker {
    pub(crate) fn inspect_managed(
        &self,
        identity: &hearth_core::Identity,
        request: &crate::broker::SignedRequest,
        body: &Inspection,
    ) -> Result<Observation> {
        if body.version != 1 {
            return Err(denied());
        }
        let account = Account {
            guild: hearth_client::introduction::Guild {
                domain: identity.guild_domain.clone(),
                key: body.broker_key.clone(),
            },
            member: identity.canonical_id(),
            key: identity.public_key.clone(),
        };
        self.once_clock(request, chrono::Utc::now, |db, _, now| {
            self.observe_managed(db, &account, &body.query, now.timestamp_millis())
        })
    }

    pub fn managed_view(&self, owner: &Account, query: &Inspect) -> Result<Observation> {
        self.transact(|db| {
            self.observe_managed(db, owner, query, chrono::Utc::now().timestamp_millis())
        })
    }

    pub(super) fn observe_managed(
        &self,
        db: &Connection,
        owner: &Account,
        query: &Inspect,
        now: i64,
    ) -> Result<Observation> {
        self.provisioned(db, owner)?;
        let data = match query {
            Inspect::Capabilities {} => Readout::Capabilities {
                capacity_version: 1,
                managed_submission: false,
                managed_intake: false,
            },
            Inspect::Capacity { query } => Readout::Capacity {
                report: Box::new(self.preflight(db, owner, query, now)?),
            },
            Inspect::Inventory => {
                let mut q=db.prepare("SELECT b.evidence FROM managed_bindings b
                    JOIN owner_devices d ON d.owner=b.owner AND d.id=b.device AND d.generation=b.generation
                    WHERE b.owner=?1 AND d.revoked_s IS NULL ORDER BY b.device LIMIT 65")?;
                let mut devices = Vec::new();
                let mut rows = q.query([&owner.member])?;
                while let Some(row) = rows.next()? {
                    let proof: Registration =
                        serde_json::from_slice(&row.get::<_, Vec<u8>>(0)?).map_err(|_| denied())?;
                    let pin = &proof.binding.body.host;
                    if pin.owner != *owner || self.verify_binding(db, pin)?.1 > now {
                        return Err(denied());
                    }
                    devices.push(pin.device.clone());
                }
                Readout::Inventory { devices }
            }
            Inspect::Stop { request_id } => {
                let (revision, counts) = super::stop::log::totals(db, owner, request_id, now)?;
                Readout::Stop {
                    request_id: request_id.clone(),
                    revision,
                    counts,
                }
            }
            Inspect::Status { job, from } => Readout::Status {
                page: page(db, owner, job, *from, now, self.active_attempt_limit(db)?)?,
            },
        };
        let view = Observation {
            version: 1,
            owner: owner.clone(),
            observed_at_ms: now,
            data,
        };
        if !view.answers(owner, query) {
            return Err(denied());
        }
        Ok(view)
    }
}

fn page(
    db: &Connection,
    owner: &Account,
    job: &str,
    from: u32,
    now: i64,
    limit: u32,
) -> Result<Page> {
    if !is_lower_hex(job, 32) {
        return Err(denied());
    }
    let reference: String = db
        .query_row(
            "SELECT o.reference FROM managed_jobs j JOIN managed_orders o ON j.job=o.job
         WHERE j.owner=?1 AND j.job=?2 AND o.retired_ms IS NULL AND o.recorded_ms<=?3",
            params![owner.member, job, now],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(denied)?;
    let a = archive(db, &reference)?;
    if a.job.requester() != owner || from >= a.job.shards() {
        return Err(denied());
    }
    let mut counts = Totals {
        total: a.job.shards(),
        ..Totals::default()
    };
    let mut q = db.prepare(
        "SELECT CASE WHEN state='open' AND attempt>=?2 THEN 'closed' ELSE state END AS effective,
         COUNT(*) FROM managed_slots WHERE job=?1 GROUP BY effective",
    )?;
    let mut result = q.query(params![job, limit])?;
    while let Some(r) = result.next()? {
        let n = r.get(1)?;
        match r.get::<_, String>(0)?.as_str() {
            "open" => counts.open = n,
            "held" => counts.held = n,
            "accepted" => counts.pending_audit = n,
            "closed" => counts.exhausted = n,
            _ => return Err(denied()),
        }
    }
    let targets = a
        .plan
        .offers
        .iter()
        .map(|o| o.body.device.target.clone())
        .collect();
    let order_expires_ms = a.plan.order.body.expires;
    let sql =
        "SELECT s.shard,s.state,s.attempt,s.slot,m.assignment,m.state,m.returned_ms,m.release,
        b.device,b.generation,t.started_ms,t.recorded_ms,d.revoked_s,d.stop_revision,
        m.execution,m.lease,m.reference,m.owner
        FROM managed_slots s
        LEFT JOIN managed_attempts m ON s.slot=m.slot AND s.attempt=m.attempt
        LEFT JOIN managed_bindings b ON b.execution=m.execution AND b.owner=m.owner
        LEFT JOIN owner_devices d ON d.owner=b.owner AND d.id=b.device AND d.generation=b.generation
        LEFT JOIN managed_starts t ON t.lease=m.lease
        WHERE s.job=?1 AND s.shard>=?2 ORDER BY s.shard LIMIT ?3";
    let mut q = db.prepare(sql)?;
    let mut raw = q.query(params![job, from, PAGE])?;
    let mut rows = Vec::new();
    while let Some(r) = raw.next()? {
        let row = read(db, r, owner, &a.job, now, limit)?;
        if a.plan.order.body.is_isolated()
            && matches!(row.phase, Phase::Waiting | Phase::Retry | Phase::Exhausted)
        {
            let slot: String = r.get(3)?;
            trial::history::prior_return(db, &reference, &slot, r.get(2)?, now)?;
        }
        rows.push(row);
    }
    Ok(Page {
        job: job.into(),
        from,
        targets,
        order_expires_ms,
        counts,
        rows,
    })
}

fn read(
    db: &Connection,
    r: &rusqlite::Row<'_>,
    owner: &Account,
    job: &hearth_client::managed::ApprovedJob,
    now: i64,
    limit: u32,
) -> Result<Row> {
    let shard = r.get(0)?;
    let state: String = r.get(1)?;
    let attempt: u32 = r.get(2)?;
    if attempt == 0 && state == "open" {
        return Ok(Row {
            shard,
            phase: Phase::Waiting,
            last: None,
        });
    }
    let a: Award = serde_json::from_slice(&r.get::<_, Vec<u8>>(4)?).map_err(|_| denied())?;
    let g = &a.grant.body;
    if g.shard != shard
        || g.attempt != attempt
        || a.task.slot != r.get::<_, String>(3)?
        || g.lease != r.get::<_, String>(15)?
        || g.reference() != r.get::<_, String>(16)?
        || owner.member != r.get::<_, String>(17)?
        || a.task.digest().as_ref() != Some(&g.task)
        || !job.covers(&a.task)
        || !a
            .grant
            .permits(&owner.guild.key, std::slice::from_ref(&a.permit))
    {
        return Err(denied());
    }
    let device = Target {
        id: r.get(8)?,
        generation: r.get(9)?,
    };
    let consent = super::queue::permission(db, &g.offer)?;
    let pin = &consent.policy.host;
    if pin.device.execution != r.get::<_, String>(14)?
        || pin.device.target != device
        || pin.owner != *owner
    {
        return Err(denied());
    }
    let stored: (Option<i64>, Option<i64>) = (r.get(10)?, r.get(11)?);
    let start = if stored != (None, None) || state == "accepted" {
        let history = super::attempt::Attempt::read(db, &g.reference())?;
        let (prefix, recorded_ms) = super::start::stored(db, &history)?.ok_or_else(denied)?;
        let started_ms = prefix.started.body.observed;
        if history.award()? != &a
            || (stored != (None, None) && stored != (Some(started_ms), Some(recorded_ms)))
        {
            return Err(denied());
        }
        Some(StartTime {
            started_ms,
            recorded_ms,
        })
    } else {
        None
    };
    let until = a.permit.body.expires;
    let outcome: String = r.get(5)?;
    let mut stop_requested = false;
    let (phase, returned) = match (state.as_str(), outcome.as_str()) {
        ("held", "held") => {
            let withdrawn: bool = db.query_row(
                "SELECT withdrawn_ms IS NOT NULL FROM managed_permissions WHERE offer=?1",
                [&g.offer],
                |r| r.get(0),
            )?;
            let barrier = consent.policy.stop_revision;
            stop_requested = withdrawn
                || r.get::<_, Option<i64>>(12)?.is_some()
                || r.get::<_, u32>(13)? != barrier;
            let phase = if stop_requested || until <= now {
                Phase::AwaitingReturn
            } else if start.is_some() {
                Phase::StartReported
            } else {
                Phase::Assigned
            };
            (phase, None)
        }
        ("accepted", "accepted") | ("open" | "closed", "surrendered" | "expired") => {
            let raw: Vec<u8> = r.get(7)?;
            let (phase, h) = if state == "accepted" {
                let proof: Signed<Handback> = serde_json::from_slice(&raw).map_err(|_| denied())?;
                (Phase::PendingAudit, proof)
            } else {
                let (proof, _): (Signed<Handback>, Option<Signed<Surrender>>) =
                    serde_json::from_slice(&raw).map_err(|_| denied())?;
                (
                    if state == "closed" || attempt >= limit {
                        Phase::Exhausted
                    } else {
                        Phase::Retry
                    },
                    proof,
                )
            };
            if !h.authentic(&pin.enforcer)
                || h.body.grant != g.reference()
                || h.body.reservation != g.reservation
                || (phase == Phase::PendingAudit && h.body.ending != Ending::Finished)
            {
                return Err(denied());
            }
            (
                phase,
                Some(ReturnTime {
                    recorded_ms: r.get(6)?,
                    ending: h.body.ending,
                    audit_deadline_ms: None,
                }),
            )
        }
        _ => return Err(denied()),
    };
    Ok(Row {
        shard,
        phase,
        last: Some(RunInfo {
            attempt,
            device,
            assigned_ms: g.issued,
            permit_expires_ms: until,
            start,
            stop_requested,
            returned,
        }),
    })
}
