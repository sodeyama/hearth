use super::*;
use hearth_client::managed::{Device as Selected, Role, view::*};

pub(super) fn busy(db: &Connection, pin: &Host) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM managed_attempts
        WHERE pool=?1 AND returned_ms IS NULL)
        OR EXISTS(SELECT 1 FROM scoped_bids
        WHERE (pool=?1 OR execution=?2) AND returned_ms IS NULL)",
        params![pin.pool, pin.device.execution],
        |r| r.get(0),
    )?)
}

impl Broker {
    pub(super) fn preflight(
        &self,
        db: &Connection,
        owner: &Account,
        q: &CapacityQuery,
        now: i64,
    ) -> Result<Preflight> {
        if owner != &q.owner || !q.valid() || now <= 0 {
            return Err(denied());
        }
        let owner_busy =
            store::active_leases_of(db, &owner.member)? >= self.config.policy.max_leases_per_worker;
        let mut rows = Vec::with_capacity(q.devices.len());
        for d in &q.devices {
            rows.push(Classification {
                target: d.target.clone(),
                reason: self.constraint(db, q, d, owner_busy, now)?,
            });
        }
        Ok(Preflight {
            query: q.clone(),
            rows,
        })
    }

    fn constraint(
        &self,
        db: &Connection,
        q: &CapacityQuery,
        device: &Selected,
        owner_busy: bool,
        now: i64,
    ) -> Result<Constraint> {
        use Constraint::*;
        let bytes=db.query_row(
            "SELECT b.evidence FROM managed_bindings b
            JOIN owner_devices d ON d.owner=b.owner AND d.id=b.device AND d.generation=b.generation
            WHERE b.owner=?1 AND b.device=?2 AND b.generation=?3 AND b.execution=?4 AND d.revoked_s IS NULL",
            params![q.owner.member,device.target.id,device.target.generation,device.execution],
            |r|r.get::<_,Vec<u8>>(0)
        ).optional()?.ok_or_else(denied)?;
        let proof: Registration = serde_json::from_slice(&bytes).map_err(|_| denied())?;
        let pin = &proof.binding.body.host;
        if pin.owner != q.owner || pin.device != *device {
            return Err(denied());
        }
        let (row, enrolled) = self.verify_binding(db, pin)?;
        if enrolled > now || row.last_seen.is_some_and(|s| s > now / 1000) {
            return Err(denied());
        }
        if row.closed_through > row.stop_revision {
            return Err(denied());
        }
        if row.closed_through < row.stop_revision {
            return Ok(StopRequested);
        }
        let Some((consent, at, withdrawn)) = consent::latest(db, pin)? else {
            return Ok(NoConsent);
        };
        let p = consent.policy;
        let o = consent.offer.body;
        if at > now || o.issued < enrolled {
            return Err(denied());
        }
        if withdrawn {
            return Ok(Withdrawn);
        }
        if o.stop_revision != row.stop_revision {
            return Ok(IntakeClosed);
        }
        if now >= o.expires {
            return Ok(Expired);
        }
        if !row.fresh(now / 1000) {
            return Ok(Stale);
        }
        if p.role != Role::Generate || p.requester != q.owner || p.primitive != q.primitive {
            return Ok(IncompatibleWork);
        }
        if p.model != q.model {
            return Ok(DifferentModel);
        }
        if !q.runtimes.contains(&p.runtime) || !self.config.approved_runtimes.contains(&p.runtime) {
            return Ok(UnsupportedRuntime);
        }
        if p.memory_gib < q.memory_gib {
            return Ok(InsufficientMemory);
        }
        if busy(db, pin)? {
            return Ok(PoolBusy);
        }
        if !scoped::order::after_bids(db, pin, &o)? {
            return Ok(Withdrawn);
        }
        if owner_busy {
            return Ok(OwnerBusy);
        }
        Ok(ReservationUnverified)
    }
}
