use super::*;
use crate::introduction::Error;
use hearth_core::SecretKey;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::offer as agreement_fixture;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Agreed,
    Active,
    Closed,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Propose,
    Approve,
    Exchange,
    End,
}

impl Transcript {
    pub fn phase(&self, now: i64) -> Phase {
        if !self.endings.is_empty() {
            Phase::Closed
        } else if self.acknowledgements.len() == 2 {
            Phase::Active
        } else if now >= self.invitation.body.expires {
            Phase::Expired
        } else if self.approvals.len() == 2 {
            Phase::Agreed
        } else {
            Phase::Pending
        }
    }

    pub fn local(
        &self,
        home: &Guild,
        peer_pin: &str,
        expected: &str,
        now: i64,
    ) -> Result<Side, Error> {
        let terms = &self.invitation.body;
        let side = terms.side(home).ok_or(Error::Invalid)?;
        if !self.valid(now)
            || terms.reference() != expected
            || terms.endpoint(side.other()).guild.key != peer_pin
        {
            return Err(Error::Invalid);
        }
        Ok(side)
    }

    pub fn transition(
        &self,
        previous: Option<&Self>,
        side: Side,
        key: &SecretKey,
        op: Operation,
        now: i64,
    ) -> Result<Self, Error> {
        let terms = &self.invitation.body;
        if key.public_key() != terms.endpoint(side).guild.key || !self.valid(now) {
            return Err(Error::Invalid);
        }
        let reference = terms.reference();
        if previous.is_some_and(|saved| !saved.valid(now) || self.invitation != saved.invitation) {
            return Err(Error::Invalid);
        }
        let empty = || Self {
            invitation: self.invitation.clone(),
            approvals: vec![],
            acknowledgements: vec![],
            endings: vec![],
        };
        if let Some(termination) = self.ending(side.other()) {
            if previous.is_none() && op != Operation::Exchange {
                return Err(Error::Invalid);
            }
            let mut closed = previous.cloned().unwrap_or_else(empty);
            match closed.ending(side.other()) {
                Some(prior) if prior != termination => return Err(Error::Invalid),
                Some(_) => return Ok(closed),
                None => closed.endings.push(termination.clone()),
            }
            return closed.valid(now).then_some(closed).ok_or(Error::Invalid);
        }
        let mut merged = match previous {
            Some(saved) => {
                if saved.phase(now) == Phase::Closed {
                    if saved == self || op == Operation::End && saved.ending(side).is_some() {
                        return Ok(saved.clone());
                    }
                    return Err(Error::Invalid);
                }
                if saved.phase(now) == Phase::Expired {
                    return Err(Error::Invalid);
                }
                saved.clone()
            }
            None => {
                if !terms.live(now)
                    || match op {
                        Operation::Propose => {
                            side != Side::Initiator
                                || !self.approvals.is_empty()
                                || !self.acknowledgements.is_empty()
                                || !self.endings.is_empty()
                        }
                        Operation::Approve | Operation::End => {
                            side != Side::Recipient || !self.endings.is_empty()
                        }
                        Operation::Exchange => true,
                    }
                {
                    return Err(Error::Invalid);
                }
                empty()
            }
        };

        for party in [side, side.other()] {
            merge(
                self.approval(party),
                merged.approval(party).cloned(),
                party == side,
                &mut merged.approvals,
            )?;
            merge(
                self.ack(party),
                merged.ack(party).cloned(),
                party == side,
                &mut merged.acknowledgements,
            )?;
            merge(
                self.ending(party),
                merged.ending(party).cloned(),
                party == side,
                &mut merged.endings,
            )?;
        }

        if merged.endings.is_empty() {
            match op {
                Operation::Propose if side != Side::Initiator => return Err(Error::Invalid),
                Operation::Approve if merged.approval(side).is_none() => {
                    merged.approvals.push(
                        Approval {
                            invitation: reference,
                            side,
                            approved: now,
                        }
                        .sign(key)?,
                    );
                }
                Operation::End => {
                    let reason = if previous.is_some_and(|p| p.phase(now) == Phase::Active) {
                        Reason::Withdraw
                    } else if side == Side::Initiator {
                        Reason::Cancel
                    } else {
                        Reason::Decline
                    };
                    merged.endings.push(
                        End {
                            invitation: reference,
                            side,
                            reason,
                            ended: now,
                        }
                        .sign(key)?,
                    );
                }
                _ => {}
            }
        }
        if !merged.valid(now) {
            return Err(Error::Invalid);
        }
        Ok(merged)
    }

    pub fn acknowledge(&self, side: Side, key: &SecretKey, now: i64) -> Result<Self, Error> {
        if !self.valid(now)
            || key.public_key() != self.invitation.body.endpoint(side).guild.key
            || self.phase(now) != Phase::Agreed
        {
            return Err(Error::Invalid);
        }
        let mut next = self.clone();
        if self.ack(side).is_none() {
            let ack = self
                .acknowledgement(side, now)
                .ok_or(Error::Invalid)?
                .sign(key)?;
            next.acknowledgements.push(ack);
        }
        if !next.valid(now) {
            return Err(Error::Invalid);
        }
        Ok(next)
    }
}

fn merge<T: Clone + Eq>(
    incoming: Option<&T>,
    existing: Option<T>,
    local: bool,
    store: &mut Vec<T>,
) -> Result<(), Error> {
    if let Some(value) = incoming {
        if let Some(saved) = existing {
            if &saved != value {
                return Err(Error::Invalid);
            }
        } else if local {
            return Err(Error::Invalid);
        } else {
            store.push(value.clone());
        }
    }
    Ok(())
}
