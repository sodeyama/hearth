pub(super) mod log;
mod release;
use super::*;
use super::{attempt::Attempt, consent::latest};
use hearth_client::{
    device::{Response, Scope},
    document::Signed,
    managed::{Barrier, Kind, StopStamp},
};
use serde::Serialize;

fn bytes<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(|_| denied())
}

fn cover_outstanding(db: &Connection, owner: &str, id: &str, scope: &Scope) -> Result<()> {
    let device = match scope {
        Scope::All => None,
        Scope::One { target } => Some(&target.id),
    };
    let missing = db.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM managed_attempts a JOIN managed_bindings b ON b.execution=a.execution
            WHERE a.owner=?1 AND a.returned_ms IS NULL AND (?3 IS NULL OR b.device=?3)
            AND NOT EXISTS(SELECT 1 FROM stop_targets t WHERE t.owner=?1 AND t.request_id=?2
                AND t.device_id=b.device AND t.generation=b.generation))
        OR EXISTS(
            SELECT 1 FROM scoped_bids s JOIN managed_bindings b ON b.execution=s.execution
            WHERE s.writer=?1 AND s.returned_ms IS NULL AND (?3 IS NULL OR b.device=?3))",
        params![owner, id, device],
        |r| r.get::<_, bool>(0),
    )?;
    if missing {
        return Err(denied());
    }
    Ok(())
}

impl Broker {
    pub(in crate::broker) fn capture_stop(
        &self,
        db: &Connection,
        owner: &str,
        reply: &Response,
        now: i64,
    ) {
        let Response::Stop {
            request_id,
            revision,
            targets,
            scope,
        } = reply
        else {
            return;
        };
        if cover_outstanding(db, owner, request_id, scope).is_err() {
            return;
        }
        let Ok((stamp, barriers)) =
            self.capture_set(db, owner, request_id, *revision, targets, now)
        else {
            return;
        };
        let _ = db.execute(
            "INSERT INTO managed_stop_sets(owner,request,stamp,targets) VALUES(?1,?2,?3,?4)",
            params![owner, request_id, stamp, barriers],
        );
    }

    fn capture_set(
        &self,
        db: &Connection,
        owner: &str,
        id: &str,
        revision: u32,
        devices: &[Device],
        now: i64,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM leases WHERE holder=?1 AND state='active')
            OR EXISTS(SELECT 1 FROM borrowed_leases WHERE member_id=?1 AND state='held')",
            [owner],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(denied());
        }
        let mut pins = Vec::new();
        for device in devices {
            let (pin, floor) = self.barrier(db, owner, id, device, now)?;
            if device.stop_revision != revision {
                return Err(denied());
            }
            pins.push((pin, floor));
        }
        log::inherit(db, id, &mut pins, now)?;
        let key = self.control_key.as_ref().ok_or_else(denied)?;
        let stamp: Signed<StopStamp> = StopStamp::capture(now, &pins)
            .ok_or_else(denied)?
            .sign(key)
            .map_err(|_| denied())?;
        let owner = &pins.first().ok_or_else(denied)?.0.host.owner;
        stamp
            .open_set(owner, id, revision, &pins, devices, now)
            .ok_or_else(denied)?;
        Ok((bytes(&stamp)?, bytes(&pins)?))
    }

    fn barrier(
        &self,
        db: &Connection,
        owner: &str,
        id: &str,
        row: &Device,
        now: i64,
    ) -> Result<(Barrier, u32)> {
        let data = db.query_row(
            "SELECT evidence FROM managed_bindings
            WHERE owner=?1 AND device=?2 AND generation=?3",
            params![owner, row.target.id, row.target.generation],
            |r| r.get::<_, Vec<u8>>(0),
        )?;
        let registration: Registration = serde_json::from_slice(&data).map_err(|_| denied())?;
        let host = registration.binding.body.host;
        let (registered, enrolled) = self.verify_binding(db, &host)?;
        if enrolled > now || host.owner.member != owner || registered != *row {
            return Err(denied());
        }
        let mut floor = scoped::stop_floor(db, &host, now)?;
        if let Some((permission, issued, _)) = latest(db, &host)? {
            if issued > now || permission.policy.stop_revision >= row.stop_revision {
                return Err(denied());
            }
            floor = floor.max(permission.policy.local_barrier);
        }
        let mut q = db.prepare(
            "SELECT reference FROM managed_attempts
            WHERE (pool=?1 OR execution=?2) AND returned_ms IS NULL LIMIT 2",
        )?;
        let mut active = q.query(params![host.pool, host.device.execution])?;
        let (grant, attempt, reservation) = if let Some(r) = active.next()? {
            let reference = r.get::<_, String>(0)?;
            let entry = Attempt::read(db, &reference)?;
            let g = &entry.award()?.grant.body;
            if active.next()?.is_some()
                || entry.permission.policy.host != host
                || g.issued > now
                || entry.permission.policy.local_barrier > floor
            {
                return Err(denied());
            }
            (reference, g.attempt, g.reservation.clone())
        } else {
            (String::new(), 0, String::new())
        };
        Ok((
            Barrier {
                host,
                request: id.into(),
                revision: row.stop_revision,
                mode: Kind::Intake,
                grant,
                attempt,
                reservation,
            },
            floor,
        ))
    }
}
