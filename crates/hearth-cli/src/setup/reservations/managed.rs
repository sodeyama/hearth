use super::*;
mod authority;
#[cfg(all(test, target_os = "linux"))]
pub(in crate::setup::reservations) use authority::private::Sealed;
mod input;
pub use authority::Authority;
use hearth_client::managed::OwnerRun;
use hearth_client::{
    document::Record,
    managed::{ApprovedJob, Disposition, OwnerPlan, Policy, Registration, Request, Task},
};
use hearth_core::execution::{Action, Limits, Observation, Window};
use hearth_daemon::{Broker, MlxRuntime, VllmRuntime};

#[derive(PartialEq, Eq)]
pub struct View<'a> {
    pub registration: &'a Registration,
    pub enrolled_ms: i64,
    pub consent: &'a Policy,
    pub installed: &'a str,
    pub available_gib: u32,
    pub local_barrier: u32,
    pub stop_revision: u32,
}

pub trait ManagedGuard: Enforcer {
    type Running;
    fn open_view(&self) -> Option<View<'_>>;
    fn start_fixed(
        &mut self,
        target: Target,
        window: Window,
        job: &ApprovedJob,
        task: &Task,
    ) -> Result<Self::Running>;
}

pub struct Assignment<'a, H = Broker> {
    pub home: &'a H,
    pub plan: &'a OwnerPlan,
    pub request: &'a Request,
    pub reply: &'a Disposition,
}

pub struct Fetch<'a, 'g, G, H = Broker> {
    guard: &'g mut G,
    source: Assignment<'a, H>,
    claim: Claim,
    job: ApprovedJob,
}

pub struct Inert<'a, 'g, G, H = Broker> {
    guard: &'g mut G,
    source: Assignment<'a, H>,
    prepared: Prepared,
}

impl<'a, 'g, G, H> Fetch<'a, 'g, G, H> {
    #[cfg(test)]
    pub(super) fn trial_inputs(&mut self) -> (&mut Window, &mut G) {
        (self.claim.trial_window(), self.guard)
    }

    pub fn inputs(&self) -> &ApprovedJob {
        &self.job
    }
    pub fn prepare(self, book: &mut Book, unit: Fingerprint) -> Result<Inert<'a, 'g, G, H>> {
        let prepared = book.prepare(self.claim, unit)?;
        Ok(Inert {
            guard: self.guard,
            source: self.source,
            prepared,
        })
    }
}

impl<'a, H: Authority> Assignment<'a, H> {
    fn run<'b>(&'b self, policy: &'b Policy) -> OwnerRun<'b> {
        OwnerRun {
            plan: self.plan,
            policy,
            request: self.request,
            reply: self.reply,
        }
    }
    fn authorize(
        &self,
        reservation: &Reservation,
        guard: &impl ManagedGuard,
    ) -> Result<(ApprovedJob, Sample)> {
        let hold = &self.request.hold.body;
        if !reservation.matches(hold) {
            return Err(Fault::Unavailable);
        }
        let local = guard.open_view().ok_or(Fault::Unavailable)?;
        let policy = local.consent;
        let job = self
            .reply
            .verify_own(self.plan, policy, self.request)
            .ok_or(Fault::InvalidResponse)?;
        let (device, enrolled) = self.home.current(self.run(policy), local.registration)?;
        let pin = &policy.host;
        if local.enrolled_ms > self.request.hold.body.issued || enrolled != local.enrolled_ms {
            return Err(Fault::Unavailable);
        }
        if !local.registration.matches(pin, &device, local.enrolled_ms)
            || policy.local_barrier != local.local_barrier
            || policy.stop_revision != local.stop_revision
            || device.stop_revision != local.stop_revision
            || device.closed_through != device.stop_revision
            || policy.runtime != local.installed
            || local.available_gib < job.memory_gb()
            || (local.installed != MlxRuntime::reference()
                && local.installed != VllmRuntime::reference())
        {
            return Err(Fault::Unavailable);
        }
        let (seen, at) = guard.live(reservation.ticket).ok_or(Fault::Unavailable)?;
        let latest = at
            .unix_ms
            .checked_add(i64::from(at.error_ms))
            .ok_or(Fault::Unavailable)?;
        if guard.open_view().as_ref() != Some(&local)
            || &seen != reservation
            || guard.exclusive_pool() != Some(reservation.pool)
            || !device.fresh(latest / 1000)
        {
            return Err(Fault::Unavailable);
        }
        Ok((job, at))
    }

    pub fn before_inputs<'g, G: ManagedGuard>(
        self,
        book: &mut Book,
        hold: Hold,
        guard: &'g mut G,
    ) -> Result<Fetch<'a, 'g, G, H>> {
        let reservation = hold.reservation();
        let (job, at) = self.authorize(reservation, guard)?;
        let a = self.reply.award.as_ref().ok_or(Fault::Unavailable)?;
        let g = &a.grant.body;
        let attempt = hex::decode(g.reference())
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or(Fault::Unavailable)?;
        let limits = Limits {
            valid_from_ms: g.issued,
            lease_end_ms: g.expires,
            consent_end_ms: self.plan.order.body.expires,
            policy_end_ms: self.request.hold.body.expires,
            reservation_end_ms: Some(reservation.ends_ms),
            shutdown_ms: hold.shutdown_ms(),
        };
        let permit = a.permit.body.window_permit();
        let claim = book.bind_after(hold, attempt, limits, permit, guard, Some(at))?;
        let local = guard.open_view().ok_or(Fault::Unavailable)?;
        self.home
            .current(self.run(local.consent), local.registration)?;
        Ok(Fetch {
            guard,
            source: self,
            claim,
            job,
        })
    }
}

struct Boundary<'a, G, H> {
    guard: &'a mut G,
    source: Assignment<'a, H>,
}

impl<G: ManagedGuard, H> Enforcer for Boundary<'_, G, H> {
    fn host_directory(&self) -> &Path {
        self.guard.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.guard.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        self.guard.live(ticket)
    }
}

impl<G: ManagedGuard, H: Authority> Guard for Boundary<'_, G, H> {
    type Running = G::Running;
    fn start_guarded(&mut self, target: Target, mut window: Window) -> Result<Self::Running> {
        let began = std::time::Instant::now();
        let (job, at) = self.source.authorize(&target.reservation, self.guard)?;
        if window.observe(at, Observation::Valid) != Action::MayStart {
            return Err(Fault::Unavailable);
        }
        let a = self.source.reply.award.as_ref().ok_or(Fault::Unavailable)?;
        let s = &self.source;
        let policy = self
            .guard
            .open_view()
            .ok_or(Fault::Unavailable)?
            .consent
            .clone();
        s.home.authorize(s.run(&policy), || {
            let elapsed = began.elapsed().as_nanos().div_ceil(1_000_000);
            if u128::from(at.monotonic_ms) + elapsed >= u128::from(window.next_check_ms()) {
                return Err(Fault::Unavailable);
            }
            self.guard.start_fixed(target, window, &job, &a.task)
        })
    }
}

impl<G: ManagedGuard, H: Authority> Inert<'_, '_, G, H> {
    pub fn monitor<S: BoundSource>(
        &mut self,
        book: &Book,
        source: S,
        max_silence: NonZeroU64,
    ) -> Result<ReservationMonitor<S>> {
        self.prepared.monitor(book, source, max_silence)
    }

    pub fn launch(self, book: &mut Book) -> Result<G::Running> {
        let mut gate = Boundary {
            source: self.source,
            guard: self.guard,
        };
        book.launch(self.prepared, &mut gate)
    }
}
