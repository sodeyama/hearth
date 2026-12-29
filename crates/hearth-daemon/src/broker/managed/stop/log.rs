use super::*;
use hearth_client::{
    document::decode,
    managed::{Counts, Proof, StopSet},
};
use hearth_core::names::is_lower_hex;

struct Log {
    revision: u32,
    devices: Vec<Device>,
    pins: Vec<(Barrier, u32)>,
    set: StopSet,
    reports: Vec<Vec<Proof>>,
    stopped: i64,
}

fn targets_at(
    db: &Connection,
    owner: &Account,
    id: &str,
    revision: u32,
    now: i64,
) -> Result<Vec<Device>> {
    let rows = store::devices::targets(db, &owner.member, id)?;
    let seconds = now.div_euclid(1000);
    if rows.iter().any(|d| {
        d.stop_revision < revision
            || d.closed_through > d.stop_revision
            || d.registered_at > seconds
            || d.closed_through >= revision && d.last_seen.is_some_and(|s| s > seconds)
    }) {
        return Err(denied());
    }
    Ok(rows)
}

impl Log {
    fn load(db: &Connection, owner: &Account, id: &str, now: i64) -> Result<Self> {
        if !is_lower_hex(id, 32) {
            return Err(denied());
        }
        let (raw, targets, revision, seconds) = db
            .query_row(
                "SELECT s.stamp,s.targets,o.revision,o.requested_s FROM managed_stop_sets s
            JOIN owner_stops o ON s.owner=o.owner AND s.request=o.request_id
            WHERE s.owner=?1 AND s.request=?2",
                params![owner.member, id],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, u32>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(denied)?;
        let stamp: Signed<StopStamp> = decode(&raw).map_err(|_| denied())?;
        let pins: Vec<(Barrier, u32)> = serde_json::from_slice(&targets).map_err(|_| denied())?;
        let devices = targets_at(db, owner, id, revision, now)?;
        if stamp.body.stopped_ms / 1000 != seconds
            || bytes(&stamp)? != raw
            || bytes(&pins)? != targets
        {
            return Err(denied());
        }
        let mut set = stamp
            .open_set(owner, id, revision, &pins, &devices, now)
            .ok_or_else(denied)?;
        let mut reports = vec![Vec::new(); pins.len()];
        let mut prior = vec![stamp.body.stopped_ms; pins.len()];
        let mut q = db.prepare(
            "SELECT device,generation,position,report,evidence,recorded_ms
            FROM managed_stop_proofs WHERE owner=?1 AND request=?2 ORDER BY device,position",
        )?;
        let mut rows = q.query(params![owner.member, id])?;
        while let Some(r) = rows.next()? {
            let target = r.get::<_, String>(0)?;
            let i = devices
                .binary_search_by(|d| d.target.id.cmp(&target))
                .map_err(|_| denied())?;
            let device = &devices[i];
            let data = r.get::<_, Vec<u8>>(4)?;
            let proof: Proof = decode(&data).map_err(|_| denied())?;
            let at = r.get::<_, i64>(5)?;
            if device.target.generation != r.get::<_, u32>(1)?
                || reports[i].len() + 1 != r.get::<_, u32>(2)? as usize
                || proof.report.body.reference() != r.get::<_, String>(3)?
                || bytes(&proof)? != data
                || !(prior[i]..=now).contains(&at)
                || device.revoked_at.is_some_and(|rev| rev < at / 1000)
                || !set.observe(device, Some(proof.clone()), at)
            {
                return Err(denied());
            }
            release::check(db, &pins[i].0, &proof, at, now)?;
            reports[i].push(proof);
            prior[i] = at;
        }
        Ok(Self {
            revision,
            devices,
            pins,
            set,
            reports,
            stopped: stamp.body.stopped_ms,
        })
    }

    fn locate(&self, host: &Host) -> Result<usize> {
        self.pins
            .iter()
            .position(|(b, _)| &b.host == host)
            .ok_or_else(denied)
    }
}

pub(super) fn inherit(
    db: &Connection,
    id: &str,
    pins: &mut [(Barrier, u32)],
    now: i64,
) -> Result<()> {
    let owner = pins.first().ok_or_else(denied)?.0.host.owner.clone();
    let mut q=db.prepare(
        "SELECT DISTINCT p.request FROM managed_stop_proofs p
         JOIN stop_targets t ON t.owner=p.owner AND t.device_id=p.device AND t.generation=p.generation
         WHERE p.owner=?1 AND t.request_id=?2"
    )?;
    let mut rows = q.query(params![owner.member, id])?;
    while let Some(row) = rows.next()? {
        let prior = Log::load(db, &owner, &row.get::<_, String>(0)?, now)?;
        for ((barrier, _), reports) in prior.pins.iter().zip(prior.reports) {
            let target = &barrier.host.device.target;
            let Ok(i) = pins.binary_search_by(|(b, _)| b.host.device.target.id.cmp(&target.id))
            else {
                continue;
            };
            let (pin, floor) = &mut pins[i];
            if &pin.host.device.target != target {
                continue;
            }
            if pin.host != barrier.host {
                return Err(denied());
            }
            for p in reports {
                *floor = (*floor).max(p.report.body.local_barrier);
            }
        }
    }
    Ok(())
}
impl Broker {
    pub fn managed_stop_barrier(&self, host: &Host, id: &str) -> Result<(Barrier, u32, i64)> {
        self.transact(|db| {
            self.verify_binding(db, host)?;
            let view = Log::load(db, &host.owner, id, chrono::Utc::now().timestamp_millis())?;
            let i = view.locate(host)?;
            let (barrier, floor) = &view.pins[i];
            Ok((barrier.clone(), *floor, view.stopped))
        })
    }

    pub fn matches_managed_stop(
        &self,
        barrier: &Barrier,
        floor: u32,
        stopped_ms: i64,
    ) -> Result<bool> {
        self.transact(|db| {
            let host = &barrier.host;
            self.provisioned(db, &host.owner)?;
            let now = chrono::Utc::now().timestamp_millis();
            let view = Log::load(db, &host.owner, &barrier.request, now)?;
            let (pinned, stored) = &view.pins[view.locate(host)?];
            Ok(pinned == barrier && *stored == floor && view.stopped == stopped_ms)
        })
    }
    pub fn record_managed_stop(&self, host: &Host, id: &str, proof: &Proof) -> Result<bool> {
        self.record_stop_at(host, id, proof, || chrono::Utc::now().timestamp_millis())
    }

    pub(in crate::broker::managed) fn record_stop_at(
        &self,
        host: &Host,
        id: &str,
        proof: &Proof,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.transact(|db|{
            self.provisioned(db,&host.owner)?;
            let now=clock();
            let mut view=Log::load(db,&host.owner,id,now)?;
            let i=view.locate(host)?;
            if view.reports[i].contains(proof){return Ok(false);}
            let (device,_)=self.verify_binding(db,host)?;
            if device!=view.devices[i] || !view.set.observe(&device,Some(proof.clone()),now){return Err(denied());}
            release::check(db,&view.pins[i].0,proof,now,now)?;
            let n=view.reports[i].len()+1;
            db.execute("INSERT INTO managed_stop_proofs(owner,request,device,generation,position,report,evidence,recorded_ms)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![host.owner.member,id,device.target.id,device.target.generation,n as u32,
                    proof.report.body.reference(),bytes(proof)?,now])?;
            Ok(true)
        })
    }

    pub fn managed_stop_counts(&self, owner: &Account, id: &str) -> Result<(u32, Counts)> {
        self.transact(|db| {
            self.provisioned(db, owner)?;
            totals(db, owner, id, chrono::Utc::now().timestamp_millis())
        })
    }
}

pub(in crate::broker::managed) fn totals(
    db: &Connection,
    owner: &Account,
    id: &str,
    now: i64,
) -> Result<(u32, Counts)> {
    if !is_lower_hex(id, 32) {
        return Err(denied());
    }
    let has = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM managed_stop_sets WHERE owner=?1 AND request=?2)",
        params![owner.member, id],
        |r| r.get::<_, bool>(0),
    )?;
    if has {
        let view = Log::load(db, owner, id, now)?;
        return Ok((view.revision, view.set.counts()));
    }
    let revision = db
        .query_row(
            "SELECT revision FROM owner_stops WHERE owner=?1 AND request_id=?2 AND requested_s<=?3",
            params![owner.member, id, now.div_euclid(1000)],
            |r| r.get::<_, u32>(0),
        )
        .optional()?
        .ok_or_else(denied)?;
    let devices = targets_at(db, owner, id, revision, now)?;
    let closed = devices
        .iter()
        .filter(|d| d.closed_through >= revision)
        .count();
    Ok((
        revision,
        Counts::control_only(closed, devices.len()).ok_or_else(denied)?,
    ))
}
