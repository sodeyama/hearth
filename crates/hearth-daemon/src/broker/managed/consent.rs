use super::*;
use hearth_client::{
    document::Signed,
    managed::{Offer, Policy},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Permission {
    pub policy: Policy,
    pub offer: Signed<Offer>,
}

impl Broker {
    pub fn enrollment_time(&self, pin: &Host, proof: &Registration) -> Result<i64> {
        Ok(self.execution_registration(pin, proof)?.1)
    }

    pub fn execution_registration(
        &self,
        pin: &Host,
        proof: &Registration,
    ) -> Result<(Device, i64)> {
        self.transact(|db| {
            let (device, enrolled) = self.verify_binding(db, pin)?;
            let bytes = serde_json::to_vec(proof).map_err(|_| denied())?;
            let sql = "SELECT EXISTS(SELECT 1 FROM managed_bindings
                WHERE execution=?1 AND evidence=?2 AND enrolled_ms=?3)";
            if !db.query_row(sql, params![pin.device.execution, bytes, enrolled], |r| {
                r.get::<_, bool>(0)
            })? {
                return Err(denied());
            }
            Ok((device, enrolled))
        })
    }

    pub(super) fn verify_binding(&self, db: &Connection, pin: &Host) -> Result<(Device, i64)> {
        self.provisioned(db, &pin.owner)?;
        let t = &pin.device.target;
        let (bytes, enrolled, reference) = db
            .query_row(
                "SELECT b.evidence,b.enrolled_ms,b.binding
            FROM managed_bindings b JOIN managed_pools p ON p.pool=b.pool
            WHERE b.device=?1 AND b.generation=?2 AND b.owner=?3 AND b.execution=?4
              AND b.pool=?5 AND b.instance=?6 AND p.enforcer=?7",
                params![
                    t.id,
                    t.generation,
                    pin.owner.member,
                    pin.device.execution,
                    pin.pool,
                    pin.instance,
                    pin.enforcer
                ],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(denied)?;
        let proof: Registration = serde_json::from_slice(&bytes).map_err(|_| inconsistent())?;
        let row = match underlying(db, pin, &proof) {
            Err(BrokerError::Unauthorized(_)) => {
                if store::devices::specific(db, &pin.owner.member, t)?
                    .is_some_and(|r| r.revoked_at.is_some())
                {
                    return Err(denied());
                }
                return Err(inconsistent());
            }
            other => other?,
        };
        if reference != proof.binding.body.reference() || !proof.matches(pin, &row, enrolled) {
            return Err(inconsistent());
        }
        Ok((row, enrolled))
    }

    pub fn record_permission(&self, policy: &Policy, signed: &Signed<Offer>) -> Result<bool> {
        self.record_permission_at(policy, signed, || chrono::Utc::now().timestamp_millis())
    }

    pub(super) fn record_permission_at(
        &self,
        policy: &Policy,
        signed: &Signed<Offer>,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        let current = Permission {
            offer: signed.clone(),
            policy: policy.clone(),
        };
        self.transact(|db| self.install_permission(db, &current, clock))
    }

    fn install_permission(
        &self,
        db: &Connection,
        current: &Permission,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        let policy = &current.policy;
        let pin = &policy.host;
        let t = &pin.device.target;
        let (row, enrolled) = self.verify_binding(db, pin)?;
        let o = &current.offer.body;
        if !policy.binds(&current.offer)
            || !scoped::order::after_bids(db, pin, o)?
            || o.issued < enrolled
            || row.closed_through != row.stop_revision
            || row.stop_revision != o.stop_revision
            || !self.config.approved_runtimes.contains(&policy.runtime)
        {
            return Err(denied());
        }
        active(db, &policy.requester, &self.config.peers)?;
        let former = latest(db, pin)?;
        let at_ms = clock();
        if !(o.issued..o.expires).contains(&at_ms) {
            return Err(denied());
        }
        if let Some((previous, created, withdrawn)) = former {
            let old = &previous.offer.body;
            if &previous == current && !withdrawn {
                return Ok(false);
            }
            if o.consent_revision <= old.consent_revision
                || o.local_barrier < old.local_barrier
                || o.stop_revision < old.stop_revision
                || created > at_ms
                || o.issued < old.issued
                || (withdrawn && o.issued <= created)
            {
                return Err(conflict("stale managed permission"));
            }
            db.execute(
                "UPDATE managed_permissions SET withdrawn_ms=?3 WHERE device=?1 AND generation=?2
                    AND withdrawn_ms IS NULL",
                params![t.id, t.generation, at_ms],
            )?;
        }
        let bytes = serde_json::to_vec(current).map_err(|_| denied())?;
        let inserted=db.execute("INSERT INTO managed_permissions(device,generation,revision,offer,request,recorded_ms,consent)
            VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT DO NOTHING",
            params![t.id,t.generation,policy.revision,o.reference(),o.id,at_ms,bytes])?;
        if inserted != 1 {
            return Err(denied());
        }
        Ok(true)
    }

    pub fn withdraw_permission(&self, pin: &Host, reference: &str) -> Result<bool> {
        self.withdraw_permission_at(pin, reference, || chrono::Utc::now().timestamp_millis())
    }

    pub(super) fn withdraw_permission_at(
        &self,
        pin: &Host,
        reference: &str,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.transact(|db|{
            let (previous,created,withdrawn)=latest(db,pin)?.ok_or_else(denied)?;
            if previous.offer.body.reference()!=reference {return Err(denied());}
            if withdrawn {return Ok(false);}
            let time=clock().max(created);
            let sql="UPDATE managed_permissions SET withdrawn_ms=?1 WHERE offer=?2 AND withdrawn_ms IS NULL";
            Ok(db.execute(sql,params![time,reference])?==1)
        })
    }
}

pub(super) fn latest(db: &Connection, pin: &Host) -> Result<Option<(Permission, i64, bool)>> {
    let t = &pin.device.target;
    let result = db
        .query_row(
            "SELECT revision,offer,consent,recorded_ms,withdrawn_ms FROM managed_permissions
        WHERE device=?1 AND generation=?2 ORDER BY revision DESC LIMIT 1",
            params![t.id, t.generation],
            |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((revision, reference, raw, at, ended)) = result else {
        return Ok(None);
    };
    let p: Permission = serde_json::from_slice(&raw).map_err(|_| inconsistent())?;
    if &p.policy.host != pin
        || !p.policy.binds(&p.offer)
        || p.policy.revision != revision
        || p.offer.body.reference() != reference
        || !(p.offer.body.issued..p.offer.body.expires).contains(&at)
        || ended.is_some_and(|e| e < at)
    {
        return Err(inconsistent());
    }
    Ok(Some((p, ended.unwrap_or(at), ended.is_some())))
}
