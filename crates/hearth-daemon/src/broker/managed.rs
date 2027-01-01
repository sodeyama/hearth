use super::{Broker, BrokerError, Member, Result, conflict, require_member, store};
use hearth_client::{
    device::Device,
    document::Record,
    managed::{Account, Host, Registration},
};
use hearth_core::Standing;
use rusqlite::{Connection, OptionalExtension, params};
mod allocate;
mod archive;
mod attempt;
mod capacity;
mod consent;
pub(super) mod directory;
mod dispatch;
mod live;
mod overview;
mod queue;
mod receipt;
mod retire;
mod trial;
pub use scoped::{ScopedOffer, ScopedPull};
mod scoped;
mod start;
mod stop;

#[cfg(test)]
mod tests;

fn inconsistent() -> BrokerError {
    BrokerError::Storage(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "managed record missing or inconsistent",
    ))
}

fn stored_one(changed: usize) -> Result<()> {
    if changed != 1 {
        return Err(inconsistent());
    }
    Ok(())
}

fn denied() -> BrokerError {
    BrokerError::Unauthorized("managed execution unavailable".into())
}

fn same_member(db: &Connection, p: &Account, peers: &[crate::PeerConfig]) -> Result<Member> {
    let m = require_member(db, &p.member)?;
    if !p.valid()
        || peers.iter().any(|peer| peer.public_key == p.key)
        || store::introductions::occupied(db, &p.key)?
        || m.identity.public_key != p.key
        || m.identity.canonical_id() != p.member
    {
        return Err(denied());
    }
    Ok(m)
}

fn eligible_member(m: &Member) -> Result<()> {
    if m.account.suspended || m.standing() == Standing::Stopped {
        return Err(denied());
    }
    Ok(())
}

fn active(db: &Connection, p: &Account, peers: &[crate::PeerConfig]) -> Result<()> {
    eligible_member(&same_member(db, p, peers)?)
}

impl Broker {
    fn enrolled_member(&self, db: &Connection, p: &Account) -> Result<Member> {
        self.check_authority(db)?;
        let key = self.control_key.as_ref().ok_or_else(denied)?;
        if key.public_key() != p.guild.key
            || self.config.domain != p.guild.domain
            || !store::devices::compatible(db, &p.guild.domain, &p.guild.key)?
        {
            return Err(denied());
        }
        same_member(db, p, &self.config.peers)
    }

    fn provisioned(&self, db: &Connection, p: &Account) -> Result<()> {
        eligible_member(&self.enrolled_member(db, p)?)
    }

    fn free_role(&self, db: &Connection, key: &str) -> Result<bool> {
        Ok(!self.config.peers.iter().any(|p| p.public_key == key)
            && !store::devices::taken(db, key)?
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM leases WHERE worker_key=?1)",
                [key],
                |r| r.get::<_, bool>(0),
            )?)
    }

    pub fn enroll_execution(&self, pin: &Host, proof: &Registration) -> Result<bool> {
        self.enroll_execution_at(pin, proof, || chrono::Utc::now().timestamp_millis())
    }

    fn enroll_execution_at(
        &self,
        pin: &Host,
        proof: &Registration,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.transact(|db| self.register_binding(db, pin, proof, clock))
    }

    fn register_binding(
        &self,
        db: &Connection,
        pin: &Host,
        proof: &Registration,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.provisioned(db, &pin.owner)?;
        let row = underlying(db, pin, proof)?;
        let t = &pin.device.target;
        let execution = &pin.device.execution;
        let binding = proof.binding.body.reference();
        let bytes = serde_json::to_vec(proof).map_err(|_| denied())?;
        let existing=db.query_row("SELECT evidence,enrolled_ms FROM managed_bindings WHERE device=?1 AND generation=?2",
                params![t.id,t.generation],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?))).optional()?;
        if let Some((saved, when)) = existing {
            if saved == bytes && proof.matches(pin, &row, when) {
                return Ok(false);
            }
            return Err(conflict("confirm a new device generation"));
        }
        let at_ms = clock();
        if !row.fresh(at_ms.div_euclid(1000))
            || row.stop_revision != row.closed_through
            || !proof.matches(pin, &row, at_ms)
            || !self.free_role(db, execution)?
        {
            return Err(denied());
        }
        let trusted = db
            .query_row(
                "SELECT enforcer FROM managed_pools WHERE pool=?1",
                [&pin.pool],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        match trusted {
            Some(k) if k == pin.enforcer => {}
            None if self.free_role(db, &pin.enforcer)? => {
                db.execute(
                    "INSERT INTO managed_pools(pool,enforcer) VALUES(?1,?2)",
                    params![pin.pool, pin.enforcer],
                )?;
            }
            _ => return Err(denied()),
        }
        if db.execute("INSERT INTO managed_bindings
                (device,generation,owner,execution,pool,instance,binding,request,enrolled_ms,evidence)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT DO NOTHING",
                params![t.id,t.generation,pin.owner.member,execution,pin.pool,pin.instance,
                    binding,proof.binding.body.id,at_ms,bytes])?!=1{
                return Err(denied());
            }
        Ok(true)
    }
}

fn underlying(db: &Connection, pin: &Host, proof: &Registration) -> Result<Device> {
    let t = &pin.device.target;
    let row = store::devices::specific(db, &pin.owner.member, t)?.ok_or_else(denied)?;
    let p = &proof.pairing;
    let raw = serde_json::to_string(p).map_err(|_| denied())?;
    if !db.query_row("SELECT EXISTS(SELECT 1 FROM owner_devices
        WHERE id=?1 AND generation=?2 AND owner=?3 AND device_key=?4 AND request_id=?5 AND proof=?6 AND revoked_s IS NULL)",
        params![t.id,t.generation,pin.owner.member,p.device_key,p.request_id,raw],|r|r.get::<_,bool>(0))? {
        return Err(denied());
    }
    Ok(row)
}
