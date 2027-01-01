use super::*;
use hearth_client::managed::{Allocation, Disposition, Outcome, Request};

impl Broker {
    pub fn poll_managed(&self, request: &Request) -> Result<Disposition> {
        self.poll_at(request, || chrono::Utc::now().timestamp_millis())
    }

    pub(super) fn poll_at(
        &self,
        request: &Request,
        clock: impl FnMut() -> i64,
    ) -> Result<Disposition> {
        let pin = &request.hold.body.host;
        let controller = self.control_key.as_ref().ok_or_else(denied)?;
        if pin.owner.guild.domain != self.config.domain
            || pin.owner.guild.key != controller.public_key()
            || !request.authentic(pin)
        {
            return Err(denied());
        }
        self.transact(|db| {
            self.check_authority(db)?;
            registered(db, pin)?;
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM trial_polls WHERE execution=?1 AND request=?2)",
                params![pin.device.execution, request.poll.body.id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(denied());
            }
            if let Some(previous) = replay(db, request)? {
                return Ok(previous);
            }
            if trial::dedicated(db, &request.hold.body.offer)? {
                return Err(denied());
            }
            self.decide_poll(
                db,
                request,
                clock,
                |now| self.assign(db, request, now),
                |_, _| true,
                |decision| Ok(decision.clone()),
            )
        })
    }

    pub(super) fn decide_poll<T>(
        &self,
        db: &Connection,
        request: &Request,
        mut clock: impl FnMut() -> i64,
        choose: impl FnOnce(i64) -> Result<Option<hearth_client::managed::Award>>,
        valid: impl FnOnce(i64, &hearth_client::managed::Award) -> bool,
        seal: impl Fn(&Disposition) -> Result<T>,
    ) -> Result<T> {
        let pin = &request.hold.body.host;
        let controller = self.control_key.as_ref().ok_or_else(denied)?;
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM scoped_bids WHERE execution=?1 AND poll=?2)
                 OR EXISTS(SELECT 1 FROM scoped_waits WHERE execution=?1 AND poll=?2)",
            params![pin.device.execution, request.poll.body.id],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(denied());
        }
        let now = clock();
        let fresh = advance(db, request)? && request.current(pin, now);
        db.execute_batch("SAVEPOINT allocation")?;
        let choice = if fresh { choose(now) } else { Err(denied()) };
        let (outcome, award) = match choice {
            Ok(Some(a)) => (Outcome::Granted, Some(a)),
            Ok(None) => (Outcome::Waiting, None),
            Err(BrokerError::Unauthorized(_)) => (Outcome::Refused, None),
            Err(e) => return Err(e),
        };
        let answer = Allocation {
            poll: request.poll.body.reference(),
            outcome,
            grant: award
                .as_ref()
                .map(|a| a.grant.body.reference())
                .unwrap_or_default(),
            permit: award
                .as_ref()
                .map(|a| a.permit.body.reference())
                .unwrap_or_default(),
            decided: now,
        }
        .sign(controller)
        .map_err(|_| denied())?;
        let value = Disposition { answer, award };
        if !value.authentic(pin, request) {
            return Err(denied());
        }
        save(db, request, &value)?;
        let sealed = seal(&value)?;
        let last = clock();
        if outcome != Outcome::Refused
            && (last < now
                || !request.current(pin, last)
                || value
                    .award
                    .as_ref()
                    .is_some_and(|a| last >= a.permit.body.expires || !valid(last, a)))
        {
            db.execute_batch("ROLLBACK TO allocation; RELEASE allocation")?;
            let answer = Allocation {
                poll: request.poll.body.reference(),
                outcome: Outcome::Refused,
                grant: String::new(),
                permit: String::new(),
                decided: now,
            }
            .sign(controller)
            .map_err(|_| denied())?;
            let refused = Disposition {
                answer,
                award: None,
            };
            if !refused.authentic(pin, request) {
                return Err(denied());
            }
            save(db, request, &refused)?;
            return seal(&refused);
        }
        db.execute_batch("RELEASE allocation")?;
        Ok(sealed)
    }
}

pub(super) fn registered(db: &Connection, pin: &Host) -> Result<()> {
    let proof: Vec<u8> = db
        .query_row(
            "SELECT evidence FROM managed_bindings WHERE execution=?1",
            [&pin.device.execution],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(denied)?;
    let original: Registration = serde_json::from_slice(&proof).map_err(|_| denied())?;
    if &original.binding.body.host != pin {
        return Err(denied());
    }
    Ok(())
}

pub(super) fn replay(db: &Connection, r: &Request) -> Result<Option<Disposition>> {
    let pin = &r.hold.body.host;
    let p = &r.poll.body;
    let old = db
        .query_row(
            "SELECT reference,evidence,disposition FROM managed_polls
         WHERE execution=?1 AND request=?2",
            params![pin.device.execution, p.id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((reference, evidence, body)) = old else {
        return Ok(None);
    };
    if reference != p.reference() || serde_json::to_vec(r).map_err(|_| denied())? != evidence {
        return Err(conflict("poll ID already used"));
    }
    let value: Disposition = serde_json::from_slice(&body).map_err(|_| denied())?;
    if !value.authentic(pin, r) {
        return Err(denied());
    }
    Ok(Some(value))
}

pub(super) fn advance(db: &Connection, r: &Request) -> Result<bool> {
    let h = &r.hold.body;
    let n = db.execute(
        "INSERT INTO managed_fences(pool,epoch,reservation)
        SELECT ?1,?2,?3 WHERE NOT EXISTS(
            SELECT 1 FROM managed_fences WHERE pool=?1 AND epoch>=?2
        ) ON CONFLICT DO NOTHING",
        params![h.host.pool, h.epoch, h.reservation],
    )?;
    if n == 0
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM managed_fences WHERE pool=?1 AND epoch>=?2)
             OR EXISTS(SELECT 1 FROM managed_fences WHERE reservation=?3)",
            params![h.host.pool, h.epoch, h.reservation],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Ok(false);
    }
    stored_one(n)?;
    Ok(true)
}

fn save(db: &Connection, r: &Request, value: &Disposition) -> Result<()> {
    let p = &r.poll.body;
    let execution = &r.hold.body.host.device.execution;
    let evidence = serde_json::to_vec(r).map_err(|_| denied())?;
    let bytes = serde_json::to_vec(value).map_err(|_| denied())?;
    let lease = value.award.as_ref().map(|a| &a.grant.body.lease);
    stored_one(db.execute(
        "INSERT INTO managed_polls(execution,request,reference,evidence,disposition,lease)
        VALUES(?1,?2,?3,?4,?5,?6)",
        params![execution, p.id, p.reference(), evidence, bytes, lease],
    )?)
}
