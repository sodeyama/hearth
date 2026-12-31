use super::super::consent::Permission;
use super::*;
use hearth_client::managed::trial::{
    DispatchAnswer, DispatchInquiry, DispatchStatus, TrialPoll, TrialReply,
};

struct Context {
    doc: Admission,
    receipt: Signed<Receipt>,
    permission: Permission,
}

impl Context {
    fn load(db: &Connection, p: &TrialPoll) -> Result<Self> {
        let h = &p.request.hold.body;
        let c = &p.claim.body;
        let sql = "SELECT submitted FROM trial_admissions
                   WHERE digest=?1 AND confirmed_order=?2 AND job=?3";
        let original: Vec<u8> = db
            .query_row(sql, params![c.admission, c.order, c.job], |row| row.get(0))
            .optional()?
            .ok_or_else(denied)?;
        let doc = Admission::decode(&original).ok_or_else(denied)?;
        let receipt =
            prior(db, &h.host.owner, &doc.intent().request, &c.admission)?.ok_or_else(denied)?;
        let permission = queue::permission(db, &h.offer)?;
        if !p.matches(&doc, &receipt, &permission.policy) {
            return Err(denied());
        }
        Ok(Self {
            doc,
            receipt,
            permission,
        })
    }

    fn recorded(&self, db: &Connection, p: &TrialPoll) -> Result<Option<TrialReply>> {
        let h = &p.request.hold.body;
        let c = &p.claim.body;
        let old = dispatch::replay(db, &p.request)?;
        let known = db
            .query_row(
                "SELECT claim,confirmation FROM trial_polls
            WHERE execution=?1 AND request=?2 AND admission=?3 AND intent=?4 AND dispatch=?5",
                params![
                    h.host.device.execution,
                    p.request.poll.body.id,
                    c.admission,
                    c.intent,
                    c.reference()
                ],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        match (old, known) {
            (None, None) => {
                if db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM trial_polls WHERE execution=?1 AND intent=?2)",
                    params![h.host.device.execution, c.intent],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(conflict("intent already used"));
                }
                Ok(None)
            }
            (Some(decision), Some((raw, answer))) => {
                if serde_json::to_vec(&(&p.claim, &p.endorsement)).map_err(|_| denied())? != raw {
                    return Err(denied());
                }
                let confirmation = document::decode(&answer).map_err(|_| denied())?;
                let saved = TrialReply {
                    confirmation,
                    decision,
                };
                if !saved.matches(p, &self.doc, &self.receipt, &self.permission.policy) {
                    return Err(denied());
                }
                Ok(Some(saved))
            }
            _ => Err(conflict("different dispatch for this poll")),
        }
    }
}

pub(in crate::broker::managed) fn recorded_attempt(
    db: &Connection,
    request: &hearth_client::managed::Request,
    decision: &hearth_client::managed::Disposition,
) -> Result<bool> {
    let raw: Vec<u8> = db
        .query_row(
            "SELECT claim FROM trial_polls WHERE execution=?1 AND request=?2",
            params![
                request.hold.body.host.device.execution,
                request.poll.body.id
            ],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(denied)?;
    if raw.len() > document::LIMIT {
        return Err(denied());
    }
    let (claim, endorsement) = serde_json::from_slice(&raw).map_err(|_| denied())?;
    let p = TrialPoll {
        claim,
        endorsement,
        request: request.clone(),
    };
    let context = Context::load(db, &p)?;
    Ok(context
        .recorded(db, &p)?
        .is_some_and(|reply| reply.decision == *decision))
}

impl Broker {
    pub fn dispatch_trial(&self, p: &TrialPoll) -> Result<TrialReply> {
        self.dispatch_trial_at(p, || chrono::Utc::now().timestamp_millis())
    }

    pub fn lookup_dispatch(
        &self,
        p: &TrialPoll,
        q: &Signed<DispatchInquiry>,
    ) -> Result<Signed<DispatchStatus>> {
        if !q.current(p, chrono::Utc::now().timestamp_millis()) {
            return Err(denied());
        }
        self.transact(|db| {
            self.enrolled_member(db, &p.request.hold.body.host.owner)?;
            let c = Self::trial_context(db, p)?;
            let decision = c.recorded(db, p)?;
            let issued = chrono::Utc::now().timestamp_millis();
            if !q.current(p, issued)
                || decision
                    .as_ref()
                    .is_some_and(|r| r.decision.answer.body.decided > issued)
            {
                return Err(denied());
            }
            DispatchStatus {
                lookup: q.body.reference(),
                dispatch: p.claim.body.reference(),
                issued,
                decision,
            }
            .sign(self.control_key.as_ref().ok_or_else(denied)?)
            .map_err(|_| denied())
        })
    }

    fn trial_context(db: &Connection, p: &TrialPoll) -> Result<Context> {
        let pin = &p.request.hold.body.host;
        dispatch::registered(db, pin)?;
        Context::load(db, p)
    }

    pub(in crate::broker::managed) fn dispatch_trial_at(
        &self,
        p: &TrialPoll,
        clock: impl FnMut() -> i64,
    ) -> Result<TrialReply> {
        if !p.authentic() {
            return Err(denied());
        }
        let r = &p.request;
        let c = &p.claim.body;
        self.transact(|db| {
            self.provisioned(db, &r.hold.body.host.owner)?;
            let context = Self::trial_context(db, p)?;
            if let Some(saved) = context.recorded(db, p)? {
                return Ok(saved);
            }
            let state = match self.check_offer_with_bid_error(db, &context.permission, inconsistent)
            {
                Ok((row, _)) => Some(row),
                Err(BrokerError::Unauthorized(_)) => None,
                Err(e) => return Err(e),
            };
            let cutoff = r.hold.body.expires.min(context.doc.plan.order.body.expires);
            self.decide_poll(
                db,
                r,
                clock,
                |now| {
                    if state.is_none() || !c.fits(now, cutoff) {
                        return Err(denied());
                    }
                    self.assign_order(db, r, now, Some((p, &context.doc, &context.receipt)))
                },
                |last, a| {
                    state
                        .as_ref()
                        .is_some_and(|row| row.fresh(last.div_euclid(1000)))
                        && c.fits(last, a.grant.body.expires.min(a.permit.body.expires))
                },
                |decision| self.store_dispatch(db, &context, p, decision),
            )
        })
    }

    fn store_dispatch(
        &self,
        db: &Connection,
        context: &Context,
        p: &TrialPoll,
        decision: &hearth_client::managed::Disposition,
    ) -> Result<TrialReply> {
        let c = &p.claim.body;
        let r = &p.request;
        let confirmation = DispatchAnswer {
            dispatch: c.reference(),
            allocation: decision.answer.body.reference(),
        }
        .sign(self.control_key.as_ref().ok_or_else(denied)?)
        .map_err(|_| denied())?;
        let value = TrialReply {
            decision: decision.clone(),
            confirmation,
        };
        if !value.matches(
            p,
            &context.doc,
            &context.receipt,
            &context.permission.policy,
        ) {
            return Err(denied());
        }
        let sql = "INSERT INTO trial_polls(execution,request,admission,intent,dispatch,claim,confirmation)
                   VALUES(?1,?2,?3,?4,?5,?6,?7)";
        stored_one(db.execute(
            sql,
            params![
                r.hold.body.host.device.execution,
                r.poll.body.id,
                c.admission,
                c.intent,
                c.reference(),
                serde_json::to_vec(&(&p.claim, &p.endorsement)).map_err(|_| denied())?,
                serde_json::to_vec(&value.confirmation).map_err(|_| denied())?,
            ],
        )?)?;
        Ok(value)
    }
}
