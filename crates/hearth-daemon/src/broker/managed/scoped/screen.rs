use super::locks::Pair;
use super::*;
use hearth_client::{
    invitation::Transcript,
    scoped::{Limits, LocalState, Provision, Route},
};

pub struct ScopedOffer<'a> {
    pub job: &'a str,
    pub invitation: Option<&'a str>,
    pub route: &'a Route,
    pub provision: &'a Provision,
    pub local: &'a dyn Fn() -> Option<LocalState<'a>>,
}

pub(super) struct Live<'a> {
    pub pair: Pair<'a>,
    pub row: Saved,
    pub doc: Option<Transcript>,
    pub now: i64,
    pub expires: i64,
}

impl Live<'_> {
    pub(super) fn limit_deadline(
        &self,
        x: &ScopedOffer<'_>,
        limits: Option<&Limits>,
    ) -> Result<i64> {
        match limits {
            Some(c) if c.covers_route(x.route, self.now) => Ok(self.expires.min(c.expires())),
            None => Ok(self.expires),
            _ => Err(denied()),
        }
    }
}

impl ScopedOffer<'_> {
    fn local_check(&self, job: &ScopedJob, doc: Option<&Transcript>, now: i64) -> Result<i64> {
        let live = (self.local)().ok_or_else(denied)?;
        self.provision
            .authorized_until(job, self.route, &live, doc, now)
            .ok_or_else(denied)
    }
}

impl Broker {
    pub(super) fn with_active<T>(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        clock: impl FnMut() -> i64,
        apply: impl FnOnce(&Live<'_>) -> Result<(T, i64)>,
    ) -> Result<T> {
        self.timed_pair(home, clock, |pair, now| {
            let (row, doc) = self.check_route(home, pair, x.job, x.invitation, x.route, now)?;
            let p = x.provision;
            let m = &p.machine.body;
            let (device, registered) = self.verify_binding(pair.provider, &m.host)?;
            let active = store::active_leases_of(pair.provider, &m.host.owner.member)?;
            if active > self.config.policy.max_leases_per_worker
                || registered > m.issued
                || !super::order::current(pair.provider, &m.host, &p.offer.body)?
                || device.stop_revision != m.stop_revision
                || device.closed_through != device.stop_revision
                || !device.fresh(now / 1000)
            {
                return Err(denied());
            }
            let present = device
                .last_seen
                .and_then(|s| s.checked_add(hearth_client::device::FRESH))
                .and_then(|s| s.checked_mul(1000))
                .ok_or_else(denied)?;
            let poll = p.request.poll.body.issued.saturating_add(60_000);
            let local = x.local_check(&row.job, doc.as_ref(), now)?;
            let expires = p
                .request
                .hold
                .body
                .expires
                .min(present)
                .min(poll)
                .min(local);
            let live = Live {
                pair,
                row,
                doc,
                now,
                expires,
            };
            let (answer, deadline) = apply(&live)?;
            let still = x.local_check(&live.row.job, live.doc.as_ref(), now)?;
            if still < expires {
                return Err(denied());
            }
            Ok((answer, deadline.min(expires)))
        })
    }

    pub(super) fn spare(&self, db: &Connection, p: &Provision) -> Result<bool> {
        let pin = &p.machine.body.host;
        let h = &p.request.hold.body;
        let n = &p.request.poll.body.id;
        let count = store::active_leases_of(db, &pin.owner.member)?;
        let busy=db.query_row(
             "SELECT EXISTS(SELECT 1 FROM managed_attempts WHERE pool=?1 AND returned_ms IS NULL)
              OR EXISTS(SELECT 1 FROM scoped_bids WHERE (pool=?1 OR execution=?2) AND returned_ms IS NULL)
              OR EXISTS(SELECT 1 FROM managed_fences WHERE (pool=?1 AND epoch>=?3) OR reservation=?4)
              OR EXISTS(SELECT 1 FROM managed_polls WHERE execution=?2 AND request=?5)
              OR EXISTS(SELECT 1 FROM scoped_waits WHERE (execution=?2 AND poll=?5) OR offer=?6)
              OR EXISTS(SELECT 1 FROM scoped_bids WHERE execution=?2 AND poll=?5)
              OR EXISTS(SELECT 1 FROM scoped_bids WHERE offer=?6)",
              params![pin.pool,pin.device.execution,h.epoch,h.reservation,n,h.offer],
              |r|r.get::<_,bool>(0))?;
        Ok(!busy && count < self.config.policy.max_leases_per_worker)
    }

    pub fn ready_scoped(&self, home: &Broker, x: &ScopedOffer<'_>) -> bool {
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                Ok((
                    v.now < v.expires && self.spare(v.pair.provider, x.provision)?,
                    v.expires,
                ))
            },
        )
        .unwrap_or(false)
    }
}
