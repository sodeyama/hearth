use super::*;
use hearth_client::{
    document::{Record, Signed},
    managed::{
        Policy,
        trial::{Admission, Receipt as Approval},
    },
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub admission: Admission,
    pub approval: Signed<Approval>,
    pub policy: Policy,
    pub profile_revision: u32,
    pub reservation: Reservation,
    pub expected_ms: NonZeroU64,
    pub shutdown_ms: NonZeroU64,
}

impl Proposal {
    pub fn minimum_ms(&self) -> Result<NonZeroU64> {
        self.expected_ms
            .checked_add(self.shutdown_ms.get())
            .filter(|ms| ms.get() < hearth_client::managed::Permit::MAX_SPAN_MS as u64)
            .ok_or(Fault::Unavailable)
    }

    pub fn offer(&self) -> Result<String> {
        let p = &self.policy;
        let h = &p.host;
        let r = &self.reservation;
        let plan = &self.admission.plan;
        let job = plan.verified().ok_or(Fault::Unavailable)?;
        let order = &plan.order.body;
        let offering = plan
            .offers
            .iter()
            .find(|o| o.body.device == h.device)
            .ok_or(Fault::Unavailable)?;
        if !self.approval.body.admitted
            || !self.approval.matches(&self.admission)
            || !p.allows(&job, order, offering)
            || p.memory_gib < job.memory_gb()
            || self.profile_revision == 0
            || !matches!(r.pool.access, Access::Shared { .. })
            || Some(r.holder) != Holder::from_host(h)
            || h.pool != hex::encode(r.pool.physical)
            || h.enforcer != format!("ed25519:{}", hex::encode(r.pool.enforcer))
            || r.begins_ms < self.approval.body.recorded_ms
            || r.ends_ms > order.expires
            || r.begins_ms < p.begins
            || r.ends_ms > p.ends
        {
            return Err(Fault::Unavailable);
        }
        Ok(offering.body.reference())
    }

    fn fits(&self, at: Sample) -> Result<()> {
        self.offer()?;
        if !self.reservation.current(at, self.minimum_ms()?) {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub(super) id: String,
    pub(super) source: Proposal,
    sample: (i64, u64, u32, u64),
    budget: TrialBudget,
}

impl Intent {
    pub fn budget(&self) -> TrialBudget {
        self.budget
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn proposal(&self) -> &Proposal {
        &self.source
    }
    pub(super) fn at(&self) -> Sample {
        let (unix_ms, monotonic_ms, error_ms, wake_generation) = self.sample;
        Sample {
            unix_ms,
            monotonic_ms,
            error_ms,
            wake_generation,
        }
    }
    pub(super) fn validate(&self, holder: Holder, pool: Pool) -> Result<()> {
        let r = self.source.reservation;
        if !hearth_core::names::is_lower_hex(&self.id, 32) || r.pool != pool || r.holder != holder {
            return Err(Fault::Conflict);
        }
        if !self.budget.covers(&r) {
            return Err(Fault::InvalidResponse);
        }
        self.source.fits(self.at())
    }

    pub(super) fn allowed(&self, db: &Connection, now: &WorkerCheck<'_>) -> Result<()> {
        if !now.at.follows(self.at()) {
            return Err(Fault::Unavailable);
        }
        self.source.budget_at(db, now)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialBudget {
    pub day_start_ms: i64,
    pub limit_ms: i64,
    pub charged_ms: i64,
    pub until_ms: i64,
}

impl TrialBudget {
    fn covers(self, r: &Reservation) -> bool {
        self.day_start_ms <= r.begins_ms
            && r.ends_ms <= self.until_ms
            && self.charged_ms >= 0
            && r.ends_ms
                .checked_sub(r.begins_ms)
                .filter(|duration| *duration > 0)
                .and_then(|duration| self.charged_ms.checked_add(duration))
                .is_some_and(|sum| sum <= self.limit_ms)
    }
}

impl Proposal {
    fn budget_at(&self, db: &Connection, now: &WorkerCheck<'_>) -> Result<TrialBudget> {
        let p = self;
        let r = &p.reservation;
        let at = now.at;
        if now.active.is_some()
            || now.revision != p.profile_revision
            || now.selection.terms != &p.policy
            || !now.selection.fits(now.profile, now.revision, r.pool)
            || now
                .conditions
                .sample_deadline(now.profile, &p.policy, at)
                .is_none()
        {
            return Err(Fault::Unavailable);
        }
        p.fits(at)?;
        let usage = usage::record(db, r.pool, now.profile, at, None)?;
        if r.begins_ms < usage.day_start_ms
            || r.ends_ms > usage.until_ms
            || now
                .profile
                .worker_hours(Sample {
                    unix_ms: r.begins_ms,
                    error_ms: 0,
                    ..at
                })
                .is_none_or(|h| h.window_end_ms < r.ends_ms)
        {
            return Err(Fault::Unavailable);
        }
        let hours = now.profile.worker_hours(at).ok_or(Fault::Unavailable)?;
        let cap = db.query_row("SELECT cap FROM accounting WHERE singleton=1", [], |row| {
            row.get::<_, i64>(0)
        })?;
        let budget = TrialBudget {
            day_start_ms: usage.day_start_ms,
            limit_ms: hours.allowance_ms.min(cap),
            charged_ms: usage.charged_ms,
            until_ms: usage.until_ms,
        };
        budget.covers(r).then_some(budget).ok_or(Fault::Unavailable)
    }
}

impl Book {
    pub fn propose_trial(
        &mut self,
        holder: Holder,
        source: Proposal,
        check: &WorkerCheck<'_>,
    ) -> Result<Intent> {
        let at = check.at;
        let r = source.reservation;
        if holder != r.holder || r.pool != self.pool {
            return Err(Fault::Conflict);
        }
        source.fits(at)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !mode(&tx)? || !schedule::enabled(&tx, self.pool)? {
            return Err(Fault::Unavailable);
        }
        let budget = match source.budget_at(&tx, check) {
            Ok(v) => v,
            Err(e) => {
                tx.commit()?;
                return Err(e);
            }
        };
        let item = Intent {
            id: crate::setup::store::id()?,
            source,
            budget,
            sample: (at.unix_ms, at.monotonic_ms, at.error_ms, at.wake_generation),
        };
        item.validate(holder, self.pool)?;
        let inserted = tx.execute(
            "INSERT INTO trial_intents(id,ticket,epoch,terms,proposal,state,closed)
            SELECT ?1,?2,?3,?4,?5,'pending',0
            WHERE ?3>coalesce((SELECT MAX(epoch) FROM trial_intents),0)
            AND NOT EXISTS(SELECT 1 FROM bookings WHERE retired=0)
            AND NOT EXISTS(SELECT 1 FROM holds WHERE returned IS NULL)
            ON CONFLICT DO NOTHING",
            params![item.id, &r.ticket, r.epoch, encode(&r)?, encode(&item)?],
        )?;
        tx.commit()?;
        if inserted != 1 {
            return Err(Fault::Conflict);
        }
        Ok(item)
    }

    pub fn pending_intent(&mut self, holder: Holder) -> Result<Option<Intent>> {
        let tx = self.db.transaction()?;
        if !mode(&tx)? || !schedule::enabled(&tx, self.pool)? {
            return Err(Fault::Unavailable);
        }
        let row = tx
            .query_row(
                "SELECT id,terms,ticket,epoch,proposal FROM trial_intents WHERE closed=0",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Id>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, terms, ticket, epoch, raw)) = row else {
            return Ok(None);
        };
        let item: Intent = decode(&raw)?;
        item.validate(holder, self.pool)?;
        let r = item.source.reservation;
        if raw != encode(&item)?
            || id != item.id
            || terms != encode(&r)?
            || ticket != r.ticket
            || epoch != r.epoch
        {
            return Err(Fault::InvalidResponse);
        }
        tx.commit()?;
        Ok(Some(item))
    }
}
