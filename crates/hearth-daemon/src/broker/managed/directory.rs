use super::*;
use hearth_client::{
    capacity::{Audience, Challenge, LIFETIME_MS},
    device::Target,
};
mod bridge;
mod clock;
mod control;
mod head;
mod view;
use chrono::Utc;
pub(in crate::broker) use clock::Clock;
pub(super) use clock::Stamp;

fn device_end_ms(device: &Device) -> Result<i64> {
    device
        .last_seen
        .and_then(|v| v.checked_add(hearth_client::device::FRESH))
        .and_then(|v| v.checked_mul(1000))
        .ok_or_else(denied)
}

impl Broker {
    pub fn capacity_challenge(
        &self,
        owner: &Account,
        target: &Target,
        audience: &Audience,
    ) -> Result<Challenge> {
        self.transact(|db| {
            let t = self.directory_time(Utc::now().timestamp_millis())?;
            self.local_challenge(db, owner, target, audience, &t)
        })
    }

    pub(super) fn local_challenge(
        &self,
        db: &Connection,
        owner: &Account,
        target: &Target,
        audience: &Audience,
        t: &Stamp,
    ) -> Result<Challenge> {
        if audience.agreement.is_some() {
            return Err(denied());
        }
        self.challenge(db, owner, target, audience, t)
    }

    fn challenge(
        &self,
        db: &Connection,
        owner: &Account,
        target: &Target,
        audience: &Audience,
        t: &Stamp,
    ) -> Result<Challenge> {
        self.provisioned(db, owner)?;
        if !audience.valid(&owner.guild) || !target.valid() {
            return Err(denied());
        }
        let proof:Vec<u8>=db.query_row("SELECT evidence FROM managed_bindings WHERE owner=?1 AND device=?2 AND generation=?3",
            params![owner.member,target.id,target.generation],|r|r.get(0)).optional()?.ok_or_else(denied)?;
        let reg: Registration = serde_json::from_slice(&proof).map_err(|_| denied())?;
        let host = reg.binding.body.host;
        let (device, enrolled) = self.verify_binding(db, &host)?;
        if enrolled > t.now
            || host.owner != *owner
            || host.device.target != *target
            || device.stop_revision != device.closed_through
            || !device.fresh(t.now / 1000)
        {
            return Err(denied());
        }
        let execution = &host.device.execution;
        let to = audience.reference();
        db.execute("DELETE FROM capacity_challenges WHERE execution=?1 AND (session!=?2 OR issued_ms<=?3 OR cutoff_ms<=?4)",
            params![execution,t.session,t.now-LIFETIME_MS,t.mono])?;
        let (used, latest): (u32, u32) = db.query_row(
            "SELECT
              (SELECT count(*) FROM capacity_challenges WHERE execution=?1 AND audience!=?2),
              coalesce((SELECT revision FROM capacity_heads WHERE execution=?1 AND audience=?2),0)",
            params![execution, to],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if used >= 32 {
            return Err(denied());
        }
        let revision = latest
            .checked_add(1)
            .filter(|r| *r < u32::MAX)
            .ok_or_else(denied)?;
        let generation = crate::random_id()?;
        let ttl = t.mono.checked_add(LIFETIME_MS).ok_or_else(denied)?;
        db.execute("INSERT INTO capacity_challenges(execution,audience,session,generation,issued_ms,cutoff_ms,stop_revision)
            VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(execution,audience) DO UPDATE SET
            session=excluded.session,generation=excluded.generation,issued_ms=excluded.issued_ms,
            cutoff_ms=excluded.cutoff_ms,stop_revision=excluded.stop_revision",
            params![execution,to,t.session,generation,t.now,ttl,device.stop_revision])?;
        Ok(Challenge {
            host,
            audience: audience.clone(),
            generation,
            revision,
            issued_ms: t.now,
        })
    }
}
