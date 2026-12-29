use super::*;
use hearth_client::{
    document::{Record, Signed},
    managed::{Disposition, Ending as Outcome, Handback, Request},
};

impl Book {
    pub fn verified_return(
        &self,
        request: &Request,
        decision: &Disposition,
        proof: &Signed<Handback>,
        now: i64,
    ) -> Result<Receipt> {
        let h = &request.hold.body;
        if !proof.returned(&h.host, request, decision, now) {
            return Err(Fault::InvalidResponse);
        }
        let sql = "SELECT terms,exit,returned FROM holds
            WHERE epoch=?1 AND exit IS NOT NULL AND returned IS NOT NULL";
        let (terms, exit, raw) = self.db.query_row(sql, [h.epoch], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let reserved: Reservation = decode(&terms)?;
        let receipt: Receipt = decode(&raw)?;
        let exit: Exit = decode(&exit)?;
        let target = self.target(&reserved)?;
        let result = &proof.body;
        let pairing = match (result.ending, exit.ending) {
            (Outcome::NoStart, Ending::NeverStarted) => true,
            (Outcome::Finished | Outcome::Interrupted, Ending::Reaped) => {
                target.unit.is_some() && target.attempt.is_some()
            }
            _ => false,
        };
        if reserved.pool != self.pool
            || !reserved.matches(h)
            || !pairing
            || exit.target != target
            || receipt.exit != exit
            || target
                .attempt
                .is_some_and(|v| hex::encode(v) != result.grant)
            || target.unit.map(hex::encode).unwrap_or_default() != result.unit
            || hex::encode(exit.proof) != result.exit
            || hex::encode(receipt.confirmation) != result.confirmation
        {
            return Err(Fault::Conflict);
        }
        let grant = decision
            .award
            .as_ref()
            .ok_or(Fault::InvalidResponse)?
            .grant
            .body
            .reference();
        if grant != result.grant {
            return Err(Fault::Conflict);
        }
        Ok(receipt)
    }
}
