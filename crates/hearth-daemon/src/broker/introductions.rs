use super::admission::{after_observation, observe};
use super::{Broker, Result, conflict, invalid};
use crate::http::controller;
use crate::store::{devices, introductions as table};
use chrono::Utc;
use hearth_client::{
    introduction::{DAY, Guild, Record, decode},
    invitation::{Endpoint, Invitation, Operation, PROTOCOL, Phase, Side, Transcript},
};
use hearth_core::SecretKey;
use rusqlite::Connection;

mod capacity;
pub(super) use capacity::confirmed;

#[cfg(test)]
mod tests;

const PENDING: u32 = 32;

fn saved(db: &Connection, id: &str) -> Result<Option<Transcript>> {
    table::read(db, id)?
        .map(|bytes| decode::<Transcript>(&bytes).map_err(|_| invalid("invalid stored invitation")))
        .transpose()
}

fn save(db: &Connection, doc: &Transcript, side: Side, now: i64) -> Result<()> {
    let terms = &doc.invitation.body;
    let peer = &terms.endpoint(side.other()).guild;
    let phase = match doc.phase(now) {
        Phase::Pending => "pending",
        Phase::Agreed => "agreed",
        Phase::Active => "active",
        Phase::Closed => "closed",
        Phase::Expired => return Err(conflict("invitation expired")),
    };
    let bytes = serde_json::to_vec(doc).map_err(|_| invalid("invalid invitation"))?;
    if !table::save(
        db,
        &terms.id,
        &peer.domain,
        &peer.key,
        phase,
        terms.expires,
        &bytes,
    )? {
        return Err(conflict("invitation ID, peer domain or key already in use"));
    }
    Ok(())
}

impl Broker {
    fn invitation_home(&self, key: &SecretKey) -> Guild {
        Guild {
            domain: self.config.domain.clone(),
            key: key.public_key(),
        }
    }

    pub fn propose_introduction(&self, origin: String, recipient: Endpoint) -> Result<Transcript> {
        let key = self.operator()?;
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| invalid("cannot create an invitation ID"))?;
        let issued = Utc::now().timestamp();
        let invitation = Invitation {
            id: hex::encode(bytes),
            initiator: Endpoint {
                guild: self.invitation_home(&key),
                origin,
            },
            recipient,
            issued,
            expires: issued
                .checked_add(DAY)
                .ok_or_else(|| invalid("time overflow"))?,
            protocol: PROTOCOL.to_owned(),
        };
        if !invitation.valid() {
            return Err(invalid("check the domains, keys and HTTPS origins"));
        }
        let doc = Transcript {
            invitation: invitation
                .sign(&key)
                .map_err(|_| invalid("cannot sign invitation"))?,
            approvals: vec![],
            acknowledgements: vec![],
            endings: vec![],
        };
        let terms = &doc.invitation.body;
        self.record_introduction(
            &doc,
            &terms.recipient.guild.key,
            &terms.reference(),
            Operation::Propose,
        )
    }

    pub fn record_introduction(
        &self,
        doc: &Transcript,
        pin: &str,
        expected: &str,
        op: Operation,
    ) -> Result<Transcript> {
        self.record_at(doc, pin, expected, op, || Utc::now().timestamp())
    }

    fn introduction_tx<T>(
        &self,
        home: &Guild,
        clock: impl FnOnce() -> i64,
        apply: impl FnOnce(&Connection, i64) -> Result<T>,
    ) -> Result<T> {
        self.transact(|db| {
            self.check_operator(db, home)?;
            let now = clock();
            if !observe(db, now)? {
                return Ok(Err(conflict("clock moved backwards")));
            }
            table::expire(db, now)?;
            after_observation(db, || apply(db, now))
        })?
    }

    fn record_at(
        &self,
        doc: &Transcript,
        pin: &str,
        expected: &str,
        op: Operation,
        mut clock: impl FnMut() -> i64,
    ) -> Result<Transcript> {
        let _offline = self.offline()?;
        let _authority = controller::peers(&self.config.data_dir, true)?;
        let key = self.operator()?;
        let home = self.invitation_home(&key);
        let id = &doc.invitation.body.id;
        let (next, side) = self.introduction_tx(&home, &mut clock, |db, now| {
            let side = doc
                .local(&home, pin, expected, now)
                .map_err(|_| invalid("invalid invitation, peer pin or confirmation"))?;
            let peer = &doc.invitation.body.endpoint(side.other()).guild;
            if self
                .config
                .peers
                .iter()
                .any(|p| p.domain == peer.domain || p.public_key == peer.key)
                || table::other_role(db, &peer.key)?
            {
                return Err(conflict(
                    "peer conflicts with a known domain or protected key",
                ));
            }
            let old = saved(db, id)?;
            let next = doc
                .transition(old.as_ref(), side, &key, op, now)
                .map_err(|_| conflict("refused or expired invitation transition"))?;
            if old.is_none()
                && matches!(next.phase(now), Phase::Pending | Phase::Agreed)
                && table::pending(db)? >= PENDING
            {
                return Err(conflict("at most 32 pending invitations"));
            }
            if old.as_ref() != Some(&next) {
                if !devices::bind(db, &home.domain, &home.key)? {
                    return Err(conflict("different home or reserved key"));
                }
                self.first_audience(db)?;
                save(db, &next, side, now)?;
            }
            Ok((next, side))
        })?;
        if next.approvals.len() != 2 || !next.endings.is_empty() || next.ack(side).is_some() {
            return Ok(next);
        }
        self.introduction_tx(&home, clock, |db, now| {
            let current = saved(db, id)?.ok_or_else(|| conflict("no saved approvals"))?;
            if current != next {
                return Err(conflict("approvals changed"));
            }
            let acknowledged = current
                .acknowledge(side, &key, now)
                .map_err(|_| conflict("acknowledgement window closed"))?;
            save(db, &acknowledged, side, now)?;
            Ok(acknowledged)
        })
    }

    pub fn review_introduction(&self, doc: &Transcript, pin: &str) -> Result<Side> {
        let _offline = self.offline()?;
        let home = self.invitation_home(&self.operator()?);
        self.introduction_tx(
            &home,
            || Utc::now().timestamp(),
            |_, now| {
                doc.local(&home, pin, &doc.invitation.body.reference(), now)
                    .map_err(|_| invalid("cannot verify introduction signatures, time or peer"))
            },
        )
    }

    pub fn introduction(&self, id: &str) -> Result<Transcript> {
        let _offline = self.offline()?;
        if !hearth_core::names::is_lower_hex(id, 32) {
            return Err(invalid("invalid invitation ID"));
        }
        let home = self.invitation_home(&self.operator()?);
        self.introduction_tx(
            &home,
            || Utc::now().timestamp(),
            |db, now| {
                let current = saved(db, id)?.ok_or(super::BrokerError::NotFound("invitation"))?;
                if current.invitation.body.id != id
                    || current.invitation.body.side(&home).is_none()
                    || !current.valid(now)
                {
                    return Err(invalid("invalid stored invitation"));
                }
                Ok(current)
            },
        )
    }
}
