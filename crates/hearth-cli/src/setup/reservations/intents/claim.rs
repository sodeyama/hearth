use super::*;

pub struct Claimed {
    pub(super) item: Intent,
    pub(super) hold: Hold,
}

impl Claimed {
    pub fn intent(&self) -> &Intent {
        &self.item
    }
    pub fn reservation(&self) -> &Reservation {
        self.hold.reservation()
    }
}

impl Intent {
    pub(in crate::setup::reservations) fn check_claim(
        &self,
        db: &Connection,
        check: &WorkerCheck<'_>,
        at: Sample,
    ) -> Result<()> {
        let p = &self.source;
        let r = &p.reservation;
        if decision::state(db, self)? != State::Booked
            || check.active.is_some()
            || !at.follows(check.at)
            || !check.at.follows(self.at())
            || check.revision != p.profile_revision
            || check.selection.terms != &p.policy
            || !check.selection.fits(check.profile, check.revision, r.pool)
            || check
                .conditions
                .sample_deadline(check.profile, &p.policy, at)
                .is_none()
            || !r.current(at, p.minimum_ms()?)
        {
            return Err(Fault::Unavailable);
        }
        self.check_active_budget(db, check, at)
    }

    pub(super) fn check_active_budget(
        &self,
        db: &Connection,
        check: &WorkerCheck<'_>,
        at: Sample,
    ) -> Result<()> {
        let p = &self.source;
        let r = &p.reservation;
        let usage = usage::record(db, r.pool, check.profile, at, Some(r))?;
        if i128::from(usage.until_ms) + i128::from(p.shutdown_ms.get()) != i128::from(r.ends_ms) {
            return Err(Fault::Conflict);
        }
        Ok(())
    }
}

impl Book {
    pub fn claim_intent(
        &mut self,
        holder: Holder,
        item: &Intent,
        enforcer: &impl Enforcer,
        check: &WorkerCheck<'_>,
    ) -> Result<Claimed> {
        let p = &item.source;
        let hold = self.reserve_for(
            holder,
            p.reservation,
            p.shutdown_ms,
            enforcer,
            Some((item, check)),
        )?;
        Ok(Claimed {
            item: item.clone(),
            hold,
        })
    }
}

impl Schedule<'_> {
    pub fn close_unpolled(&mut self, item: &Intent, receipt: &Receipt) -> Result<()> {
        self.close_idle(item, receipt, false)
    }

    pub fn close_unassigned(&mut self, item: &Intent, receipt: &Receipt) -> Result<()> {
        self.close_idle(item, receipt, true)
    }

    fn close_idle(&mut self, item: &Intent, receipt: &Receipt, polled: bool) -> Result<()> {
        let r = &item.source.reservation;
        let tx = self.write(r)?;
        let target = release::target(&tx, r)?;
        let stage = decision::state(&tx, item)?;
        if polled {
            let (_, known) = dispatch::journal(&tx, r.pool, r.holder, item)?;
            if known.is_none_or(|reply| reply.decision.award.is_some()) {
                return Err(Fault::Conflict);
            }
        } else if tx.query_row(
            "SELECT poll IS NOT NULL FROM trial_intents WHERE id=?1",
            [item.id()],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Fault::Conflict);
        }
        if !matches!(stage, State::Released | State::Closed)
            || target.attempt.is_some()
            || target.unit.is_some()
            || receipt.confirmation == [0; 32]
            || receipt.exit.ending != Ending::NeverStarted
            || !release::exit_valid(&receipt.exit, &target)
            || !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM trial_intents i
                JOIN bookings b ON b.ticket=i.ticket JOIN holds h ON h.ticket=b.ticket
                WHERE i.id=?1 AND (i.poll IS NOT NULL OR b.cancelled=1) AND b.retired=1
                AND b.receipt=?2 AND h.returned=?2 AND h.exit=?3)",
                params![item.id, encode(receipt)?, encode(&receipt.exit)?],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(Fault::Conflict);
        }
        if stage == State::Released
            && tx.execute(
                "UPDATE trial_intents SET closed=1 WHERE id=?1 AND closed=0",
                [&item.id],
            )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(())
    }
}
