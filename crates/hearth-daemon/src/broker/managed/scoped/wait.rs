use super::*;
use hearth_client::scoped::Provision;
use hearth_core::SigningPayload;
use provider::document;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Waiting {
    pub poll: String,
    pub terms: (String, String),
    pub issued: i64,
}

impl Record for Waiting {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/wait/v1")
            .field(&self.poll)
            .field(&self.terms.0)
            .field(&self.terms.1)
            .field(self.issued.to_be_bytes())
    }
}

pub(super) struct Entry {
    pub provision: Provision,
    pub answer: Signed<Waiting>,
}

pub(super) fn read(db: &Connection, pin: &Host, id: &str) -> Result<Option<Entry>> {
    let row = db
        .query_row(
            "SELECT provision,answer,reference,offer,reservation,issued_ms
        FROM scoped_waits WHERE execution=?1 AND poll=?2",
            params![pin.device.execution, id],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((raw, reply, reference, offer, ticket, at)) = row else {
        return Ok(None);
    };
    let p: Provision = decode(&raw).map_err(|_| denied())?;
    let answer: Signed<Waiting> = decode(&reply).map_err(|_| denied())?;
    let a = &answer.body;
    let req = &p.request;
    let h = &req.hold.body;
    let o = &p.offer.body;
    if &p.machine.body.host != pin
        || !pin.valid()
        || document(&p)? != raw
        || document(&answer)? != reply
        || a.issued != at
        || a.reference() != reference
        || !answer.authentic(&pin.owner.guild.key)
        || !is_lower_hex(&a.terms.0, 64)
        || !(a.terms.1.is_empty() || is_lower_hex(&a.terms.1, 64))
        || a.poll != req.poll.body.reference()
        || req.poll.body.id != id
        || h.reservation != ticket
        || h.offer != offer
        || o.reference() != offer
        || !req.current(pin, at)
        || o.owner != pin.owner
        || o.device != pin.device
        || o.instance != pin.instance
        || o.policy != p.machine.body.reference()
        || !p.machine.authentic(&pin.owner.key)
        || !p.offer.authentic(&pin.device.execution)
    {
        return Err(denied());
    }
    Ok(Some(Entry {
        provision: p,
        answer,
    }))
}

pub(super) fn latest(db: &Connection, pin: &Host) -> Result<Option<Entry>> {
    let id=db.query_row("SELECT poll FROM scoped_waits WHERE execution=?1 ORDER BY issued_ms DESC,rowid DESC LIMIT 1",
        [&pin.device.execution],|r|r.get::<_,String>(0)).optional()?;
    let Some(id) = id else { return Ok(None) };
    Ok(Some(read(db, pin, &id)?.ok_or_else(denied)?))
}
