use super::*;
use hearth_client::{capacity::Access, document::Signed};
use hearth_core::names::is_lower_hex;

pub(in crate::broker) fn confirmed(
    db: &Connection,
    id: &str,
    peer: &Guild,
    now: i64,
) -> Result<Transcript> {
    if !is_lower_hex(id,32) || !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM introductions WHERE id=?1 AND domain=?2 AND peer_key=?3 AND phase='active')",
        rusqlite::params![id,peer.domain,peer.key],|r|r.get::<_,bool>(0))?{
        return Err(invalid("no matching active introduction"));
    }
    let doc = saved(db, id)?.ok_or_else(|| invalid("missing active introduction"))?;
    if doc.invitation.body.id != id || !doc.valid(now) || doc.phase(now) != Phase::Active {
        return Err(invalid("invalid active introduction"));
    }
    Ok(doc)
}

impl Broker {
    pub fn approve_capacity(
        &self,
        id: &str,
        peer: &Guild,
        reference: &str,
    ) -> Result<Signed<Access>> {
        self.approve_capacity_at(id, peer, reference, || Utc::now().timestamp())
    }

    pub(super) fn approve_capacity_at(
        &self,
        id: &str,
        peer: &Guild,
        reference: &str,
        clock: impl FnOnce() -> i64,
    ) -> Result<Signed<Access>> {
        let _offline = self.offline()?;
        let _authority = controller::peers(&self.config.data_dir, false)?;
        let key = self.operator()?;
        let home = self.invitation_home(&key);
        self.introduction_tx(&home, clock, |db, now| {
            let doc = confirmed(db, id, peer, now)?;
            let side = doc
                .local(&home, &peer.key, reference, now)
                .map_err(|_| invalid("check both Guilds and the invitation reference"))?;
            if &doc.invitation.body.endpoint(side.other()).guild != peer {
                return Err(invalid("different partner"));
            }
            let end = now
                .checked_add(900)
                .ok_or_else(|| invalid("clock overflow"))?;
            Access::proposal(&doc, &home, now, end)
                .ok_or_else(|| invalid("cannot approve a capacity agreement"))?
                .sign(&key)
                .map_err(|_| invalid("cannot sign the local approval"))
        })
    }
}
