use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub reservation: Reservation,
    pub attempt: Option<Fingerprint>,
    pub unit: Option<Fingerprint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ending {
    NeverStarted,
    Reaped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    pub target: Target,
    pub ending: Ending,
    pub proof: Fingerprint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub exit: Exit,
    pub confirmation: Fingerprint,
}

pub trait Custodian: Enforcer {
    fn verified_exit(&self, target: &Target) -> Option<Exit>;
    fn previous_receipt(&self, ticket: Id) -> Option<Receipt>;
    fn quarantine(&self, ticket: Id) -> Option<Reservation>;
    fn return_exact(&mut self, exit: &Exit) -> Option<Receipt>;
}

pub(super) fn target(db: &Connection, reservation: &Reservation) -> Result<Target> {
    Ok(db.query_row(
        "SELECT attempt,unit FROM holds WHERE ticket=?1 AND terms=?2",
        params![&reservation.ticket, encode(reservation)?],
        |r| {
            Ok(Target {
                reservation: *reservation,
                attempt: r.get(0)?,
                unit: r.get(1)?,
            })
        },
    )?)
}

pub(super) fn exit_valid(exit: &Exit, expected: &Target) -> bool {
    &exit.target == expected
        && exit.proof != [0; 32]
        && (exit.ending == Ending::NeverStarted
            || expected.attempt.is_some() && expected.unit.is_some())
}

impl Book {
    fn authorized(&self, expected: &Reservation, source: &impl Custodian) -> Result<()> {
        if self.pool != expected.pool
            || source.exclusive_pool() != Some(self.pool)
            || source.host_directory().canonicalize()? != self.root
        {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }

    pub fn target(&self, expected: &Reservation) -> Result<Target> {
        target(&self.db, expected)
    }

    pub fn record_exit(&mut self, expected: &Reservation, source: &impl Custodian) -> Result<Exit> {
        self.authorized(expected, source)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let target = target(&tx, expected)?;
        intents::verify_target(&tx, &target)?;
        let saved: Option<String> = tx.query_row(
            "SELECT exit FROM holds WHERE ticket=?1",
            [&expected.ticket],
            |r| r.get(0),
        )?;
        if let Some(raw) = saved {
            let proof = decode(&raw)?;
            return exit_valid(&proof, &target)
                .then_some(proof)
                .ok_or(Fault::InvalidResponse);
        }
        let evidence = source
            .verified_exit(&target)
            .filter(|e| exit_valid(e, &target))
            .ok_or(Fault::Unavailable)?;
        let changed = tx.execute(
            "UPDATE holds SET exit=?1 WHERE ticket=?2 AND exit IS NULL AND returned IS NULL",
            params![encode(&evidence)?, &expected.ticket],
        )?;
        if changed != 1 {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(evidence)
    }

    pub fn hand_back(
        &mut self,
        expected: &Reservation,
        source: &mut impl Custodian,
    ) -> Result<Receipt> {
        self.authorized(expected, source)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let target = target(&tx, expected)?;
        intents::verify_target(&tx, &target)?;
        let ticket = &expected.ticket;
        let (proof, stored): (String, Option<String>) = tx.query_row(
            "SELECT exit,returned FROM holds WHERE ticket=?1 AND exit IS NOT NULL",
            [ticket],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let exit = decode::<Exit>(&proof)?;
        if !exit_valid(&exit, &target) {
            return Err(Fault::InvalidResponse);
        }
        let valid = |r: &Receipt| r.exit == exit && r.confirmation != [0; 32];
        if let Some(raw) = stored {
            let receipt = decode(&raw)?;
            return valid(&receipt)
                .then_some(receipt)
                .ok_or(Fault::InvalidResponse);
        }
        let reply = match source.previous_receipt(*ticket) {
            Some(prior) => Some(prior),
            None if source.quarantine(*ticket) == Some(*expected) => source.return_exact(&exit),
            None => None,
        };
        let receipt = reply.filter(valid).ok_or(Fault::Unavailable)?;
        let changed = tx.execute(
            "UPDATE holds SET returned=?1 WHERE ticket=?2 AND exit=?3 AND returned IS NULL",
            params![encode(&receipt)?, ticket, proof],
        )?;
        if changed != 1 {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(receipt)
    }
}
