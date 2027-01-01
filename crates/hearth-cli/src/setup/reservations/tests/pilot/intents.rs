use super::*;
pub(super) mod distribution;
mod race;
use crate::setup::{
    reservations::intents::{Intent, Proposal},
    schema::Role as ProfileRole,
    settings::Profile,
    store,
};
use chrono::Timelike;
use hearth_client::{
    document::Signed,
    managed::trial::{Admission, Intent as RequestIntent, Receipt as Approval, Review, Support},
};
use serde_json::json;

struct Lab {
    pilot: Pilot,
    doc: Admission,
    receipt: Signed<Approval>,
}

impl Lab {
    async fn admitted(count: u8) -> Self {
        let writers = vec![(MlxRuntime::reference(), 4); count as usize];
        let pilot = Pilot::stage(&writers, count.into(), false, None, |text, _| text, false).await;
        Self::admit(pilot)
    }

    fn admit(pilot: Pilot) -> Self {
        let count = u8::try_from(pilot.plan.offers.len()).unwrap();
        let data = pilot._dir.path().join("home");
        let keypair = create_missing_broker_key(&data).unwrap();
        let at = now();
        let review = Review {
            proposal: store::id().unwrap(),
            revision: 1,
            prepared_ms: at - 1000,
            deadline_ms: at + 600_000,
        };
        let plan = &pilot.plan;
        let intent = RequestIntent::prepare(plan, review, store::id().unwrap(), at).unwrap();
        let mut support = vec![Support::attest(&intent, plan, &keypair, at).unwrap()];
        for n in 1..=count {
            support.push(Support::attest(&intent, plan, &key(n + 10), now()).unwrap());
        }
        let expected = intent.reference();
        let doc =
            Admission::approve(intent, plan.clone(), support, &expected, &key(2), now()).unwrap();
        let receipt = pilot.home.admit_trial(&doc).unwrap();
        assert!(receipt.body.admitted);
        Self {
            pilot,
            doc,
            receipt,
        }
    }
    fn host(&self, index: usize) -> Worker {
        let node = &self.pilot.nodes[index];
        let mut book = Book::open(&node.local).unwrap();
        book.install_trial_schedule().unwrap();
        let source = Proposal {
            admission: self.doc.clone(),
            approval: self.receipt.clone(),
            policy: node.consent.clone(),
            profile_revision: 2,
            reservation: node.proposal(1, 120_000),
            expected_ms: NonZeroU64::new(10_000).unwrap(),
            shutdown_ms: BUDGET,
        };
        let digest = source.policy.digest().unwrap();
        let offset = 60 * (12 - i64::from(Utc::now().hour()));
        let profile=Profile{roles:[ProfileRole::Worker].into(),settings:[
           ("worker.schedule".into(),json!([{"days":[1,2,3,4,5,6,7],"start":"00:00","end":"23:59","utc_offset_minutes":offset}])),
           ("worker.daily_minutes".into(),json!(60)),
           ("worker.runtimes".into(),json!([{"runner":if source.policy.runtime==MlxRuntime::reference(){"mlx-lm"}else{"vllm"},"reference":source.policy.runtime}])),
           ("worker.primitives".into(),json!([source.policy.primitive.as_str()])),
           ("worker.vram_gb".into(),json!(4)),
           ("worker.memory_budget_mib".into(),json!(4096)),
           ("worker.load_limit".into(),json!(50)),
           ("worker.reservation".into(),json!("external")),
           ("worker.recipients".into(),json!([source.policy.requester.member])),
        ].into()};
        profile.validate().unwrap();
        let mut local = node.local.clone();
        local.at.unix_ms = source.reservation.begins_ms;
        book.approve_pool_profiles(&local, 0, offset as i16, &[&profile], local.at)
            .unwrap();
        Worker {
            source,
            digest,
            profile,
            local,
        }
    }
}

struct Worker {
    source: Proposal,
    digest: String,
    profile: Profile,
    local: Local,
}
impl Worker {
    fn check(&self) -> WorkerCheck<'_> {
        let p = &self.source.policy;
        let at = self.local.at;
        WorkerCheck {
            profile: &self.profile,
            revision: self.source.profile_revision,
            at,
            active: None,
            selection: Selection {
                pin: &p.host,
                terms: p,
                digest: &self.digest,
                profile_revision: self.source.profile_revision,
                access: self.source.reservation.pool.access,
            },
            conditions: Conditions {
                measured: at,
                expires_ms: at.unix_ms + 800,
                idle: Some(true),
                external_power: Some(true),
                thermal: Some(Thermal::Nominal),
                load_percent: Some(20),
                available_mib: Some(4096),
                installed: Some(&p.runtime),
                other_slots: Some(0),
            },
        }
    }
    fn open(&self) -> Book {
        Book::open(&self.local).unwrap()
    }
    fn holder(&self) -> Holder {
        self.source.reservation.holder
    }
    fn propose(&self) -> Intent {
        self.open()
            .propose_trial(self.holder(), self.source.clone(), &self.check())
            .unwrap()
    }
}

#[tokio::test]
async fn an_unanswered_reservation_intent_persists_across_handles_without_granting_anything() {
    let l = Lab::admitted(1).await;
    let mut w = l.host(0);
    let mut b = w.open();
    let h = w.holder();
    assert!(b.pending_intent(h).unwrap().is_none());
    let other = Holder {
        instance: [31; 16],
        ..h
    };
    assert!(
        b.propose_trial(other, w.source.clone(), &w.check())
            .is_err()
    );
    let mut bad = w.source.clone();
    bad.approval.body.admitted = false;
    assert!(b.propose_trial(h, bad, &w.check()).is_err());
    let mut exact = w.source.clone();
    exact.expected_ms = NonZeroU64::new(53_000).unwrap();
    assert!(b.propose_trial(h, exact, &w.check()).is_err());
    let mut late = w.source.clone();
    late.expected_ms = NonZeroU64::new(113_000).unwrap();
    assert!(b.propose_trial(h, late, &w.check()).is_err());
    assert!(b.pending_intent(h).unwrap().is_none());
    let pending = w.propose();
    assert!(b.pending_intent(other).is_err());
    assert!(b.pending_intent(h).unwrap().as_ref() == Some(&pending));
    assert!(b.outstanding().unwrap().is_none());
    assert!(b.schedule(h).unwrap().outstanding().unwrap().is_none());
    w.source.reservation.ticket = [95; 16];
    w.source.reservation.epoch += 1;
    assert!(b.propose_trial(h, w.source.clone(), &w.check()).is_err());
    assert!(w.open().pending_intent(h).unwrap().as_ref() == Some(&pending));
}

#[tokio::test]
async fn an_authority_freezes_grants_and_rejects_every_delayed_decision() {
    use crate::setup::reservations::intents::State;
    let lab = Lab::admitted(1).await;
    let mut w = lab.host(0);
    let h = w.holder();
    let one = w.propose();
    let grant =
        |b: &mut Book, i: &Intent, c: &WorkerCheck<'_>| b.schedule(h).unwrap().grant_intent(i, c);
    let state = |b: &mut Book, i: &Intent| b.schedule(h).unwrap().observe_intent(i).unwrap();
    let mut b = w.open();
    assert_eq!(state(&mut b, &one), State::Pending);
    b.schedule(h).unwrap().abort_intent(&one).unwrap();
    assert_eq!(state(&mut w.open(), &one), State::Denied);
    assert!(grant(&mut b, &one, &w.check()).is_err());
    assert!(b.propose_trial(h, w.source.clone(), &w.check()).is_err());
    w.source.reservation.ticket = [95; 16];
    assert!(b.propose_trial(h, w.source.clone(), &w.check()).is_err());
    w.source.reservation.epoch += 1;
    let second = w.propose();
    grant(&mut b, &second, &w.check()).unwrap();
    assert_eq!(state(&mut w.open(), &second), State::Booked);
    assert!(grant(&mut w.open(), &second, &w.check()).is_err());
    assert!(b.schedule(h).unwrap().abort_intent(&second).is_err());
    b.schedule(h).unwrap().close_unused(&second).unwrap();
    assert_eq!(state(&mut w.open(), &second), State::Closed);
    w.source.reservation.ticket = [96; 16];
    w.source.reservation.epoch += 1;
    let third = w.propose();
    b.schedule(h).unwrap().close_unused(&second).unwrap();
    assert_eq!(state(&mut w.open(), &third), State::Pending);
    let mut changed = w.check();
    changed.conditions.idle = Some(false);
    assert!(grant(&mut b, &third, &changed).is_err());
    assert_eq!(state(&mut w.open(), &third), State::Denied);
    assert!(grant(&mut b, &third, &w.check()).is_err());
}

#[tokio::test]
async fn a_claim_locks_the_exact_booking_until_never_started_exit_and_return() {
    use crate::setup::reservations::intents::State;
    let mut l = Lab::admitted(1).await;
    let mut w = l.host(0);
    let mut b = w.open();
    let h = w.holder();
    let item = w.propose();
    let r = w.source.reservation;
    b.schedule(h)
        .unwrap()
        .grant_intent(&item, &w.check())
        .unwrap();
    assert!(b.claim_intent(h, &item, &w.local, &w.check()).is_err());
    w.local.observed = Some(r);
    assert!(b.reserve(h, r, BUDGET, &w.local).is_err());
    let mut mismatch = w.check();
    mismatch.revision += 1;
    assert!(b.claim_intent(h, &item, &w.local, &mismatch).is_err());
    let held = b.claim_intent(h, &item, &w.local, &w.check()).unwrap();
    assert_eq!(held.reservation(), &r);
    assert!(held.intent() == &item);
    assert!(
        w.open()
            .claim_intent(h, &item, &w.local, &w.check())
            .is_err()
    );
    assert!(b.schedule(h).unwrap().close_unused(&item).is_err());
    let target = b.target(&r).unwrap();
    let exit = Exit {
        target,
        ending: Ending::NeverStarted,
        proof: [71; 32],
    };
    let worker = &mut l.pilot.nodes[0];
    worker.local = w.local.clone();
    let mut source = evidence::custodian(worker, exit);
    assert!(b.hand_back(&r, &mut source).is_err());
    assert!(b.record_exit(&r, &source).is_err());
    assert!(w.open().hand_back(&r, &mut source).is_err());
    assert_eq!(w.open().outstanding().unwrap(), Some(r));
    b.schedule(h).unwrap().cancel(r).unwrap();
    assert_eq!(b.record_exit(&r, &source).unwrap(), exit);
    let receipt = b.hand_back(&r, &mut source).unwrap();
    drop(b);
    let mut recovered = w.open();
    let mut schedule = recovered.schedule(h).unwrap();
    assert_eq!(schedule.observe_intent(&item).unwrap(), State::Claimed);
    assert!(schedule.close_unpolled(&item, &receipt).is_err());
    schedule.acknowledge(r, receipt).unwrap();
    assert_eq!(schedule.observe_intent(&item).unwrap(), State::Released);
    let other = Receipt {
        confirmation: [81; 32],
        ..receipt
    };
    assert!(schedule.close_unpolled(&item, &other).is_err());
    schedule.close_unpolled(&item, &receipt).unwrap();
    assert_eq!(schedule.observe_intent(&item).unwrap(), State::Closed);
    schedule.close_unpolled(&item, &receipt).unwrap();
    assert!(w.open().pending_intent(h).unwrap().is_none());
}

#[tokio::test]
async fn an_intent_retains_its_budget_but_a_lower_current_limit_prevents_booking() {
    let lab = Lab::admitted(1).await;
    let mut w = lab.host(0);
    let h = w.holder();
    let mut b = w.open();
    let first = w.propose();
    let initial = first.budget();
    assert_eq!(initial.charged_ms, 0);
    assert_eq!(initial.limit_ms, 3_600_000);
    let mut scheduler = b.schedule(h).unwrap();
    scheduler.grant_intent(&first, &w.check()).unwrap();
    scheduler.close_unused(&first).unwrap();
    w.source.reservation.ticket = [92; 16];
    w.source.reservation.epoch += 1;
    let next = w.propose();
    let before = next.budget();
    assert_eq!(before.day_start_ms, initial.day_start_ms);
    assert_eq!(before.limit_ms, initial.limit_ms);
    assert_eq!(before.charged_ms, 120_000);
    assert_eq!(before.until_ms, initial.until_ms - 120_000);
    let mut reduced = w.profile.clone();
    reduced
        .settings
        .insert("worker.daily_minutes".into(), json!(1));
    let offset = w.profile.get("worker.schedule")[0]["utc_offset_minutes"]
        .as_i64()
        .unwrap();
    b.approve_pool_profiles(
        &w.local,
        1,
        offset as i16,
        &[&w.profile, &reduced],
        w.local.at,
    )
    .unwrap();
    let recovered = w.open().pending_intent(h).unwrap().unwrap();
    assert_eq!(recovered.budget(), before);
    let mut scheduler = b.schedule(h).unwrap();
    assert!(scheduler.grant_intent(&recovered, &w.check()).is_err());
    assert_eq!(
        scheduler.observe_intent(&next).unwrap(),
        crate::setup::reservations::intents::State::Denied
    );
    assert!(scheduler.outstanding().unwrap().is_none());
    let persisted: String =
        b.db.query_row(
            "SELECT proposal FROM trial_intents WHERE id=?1 AND closed=1",
            [next.id()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(decode::<Intent>(&persisted).unwrap().budget(), before);
}

use crate::setup::reservations::intents::TrialAuthority;
use hearth_client::managed::trial::{Dispatch, Endorsement};

thread_local! {
    static ENDORSEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl TrialAuthority for Local {
    fn endorse(
        &self,
        item: &Intent,
        c: &Signed<Dispatch>,
        r: &Request,
    ) -> Option<Signed<Endorsement>> {
        ENDORSEMENTS.with(|n| n.set(n.get() + 1));
        let (actual, at) = self.live(item.proposal().reservation.ticket)?;
        if self.exclusive_pool() != Some(actual.pool) || !item.confirms(c, r, &actual, at) {
            return None;
        }
        Endorsement::attest(c, r, &key(actual.holder.device[0] + 20))
    }
}

impl Worker {
    fn claim(&mut self, b: &mut Book) -> crate::setup::reservations::intents::Claimed {
        let i = self.propose();
        b.schedule(self.holder())
            .unwrap()
            .grant_intent(&i, &self.check())
            .unwrap();
        self.local.observed = Some(self.source.reservation);
        b.claim_intent(self.holder(), &i, &self.local, &self.check())
            .unwrap()
    }

    fn request(&self) -> Request {
        let h = &self.source.policy.host;
        let r = &self.source.reservation;
        let offer = self.source.offer().unwrap();
        let n = self.holder().device[0];
        let issued = self.local.at.unix_ms;
        let hold = PoolHold {
            host: h.clone(),
            offer: offer.clone(),
            reservation: r.commitment(),
            epoch: r.epoch,
            memory_gib: self.source.policy.memory_gib,
            issued,
            expires: r.ends_ms,
        }
        .sign(&key(20 + n))
        .unwrap();
        let poll = Poll {
            home: h.owner.guild.clone(),
            target: h.device.target.clone(),
            offer,
            hold: hold.body.reference(),
            id: store::id().unwrap(),
            issued,
        }
        .sign(&key(10 + n))
        .unwrap();
        Request { hold, poll }
    }

    fn prepare(
        &self,
        b: &mut Book,
        claimed: &crate::setup::reservations::intents::Claimed,
    ) -> hearth_client::managed::trial::TrialPoll {
        let t = b.target(claimed.reservation()).unwrap();
        let check = WorkerCheck {
            active: Some(&t),
            ..self.check()
        };
        b.prepare_trial_poll(
            claimed,
            self.request(),
            &key(self.holder().device[0] + 10),
            &check,
            &self.local,
        )
        .unwrap()
    }
}

#[tokio::test]
async fn only_one_signed_poll_is_available_for_a_claim() {
    let l = Lab::admitted(1).await;
    let mut w = l.host(0);
    let mut b = w.open();
    let claimed = w.claim(&mut b);
    let item = claimed.intent();
    let t = b.target(claimed.reservation()).unwrap();
    let check = WorkerCheck {
        active: Some(&t),
        ..w.check()
    };
    assert!(
        b.prepare_trial_poll(&claimed, w.request(), &key(12), &check, &w.local)
            .is_err()
    );
    assert!(
        b.prepare_trial_poll(&claimed, w.request(), &key(11), &w.check(), &w.local)
            .is_err()
    );
    ENDORSEMENTS.with(|n| n.set(0));
    let poll = w.prepare(&mut b, &claimed);
    ENDORSEMENTS.with(|n| assert_eq!(n.get(), 1));
    let mut altered = poll.claim.body.clone();
    altered.minimum_ms += 1;
    let signed = altered.sign(&key(11)).unwrap();
    assert!(w.local.endorse(item, &signed, &poll.request).is_none());
    let calls = ENDORSEMENTS.with(std::cell::Cell::get);
    assert!(
        b.prepare_trial_poll(&claimed, w.request(), &key(11), &check, &w.local)
            .is_err()
    );
    ENDORSEMENTS.with(|n| assert_eq!(n.get(), calls));
    let saved: String = w
        .open()
        .db
        .query_row(
            "SELECT poll FROM trial_intents WHERE id=?1",
            [item.id()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, encode(&poll).unwrap());
}

#[tokio::test]
async fn a_cancelled_reservation_cannot_prepare_its_first_trial_dispatch() {
    let l = Lab::admitted(1).await;
    let mut w = l.host(0);
    let mut b = w.open();
    let claimed = w.claim(&mut b);
    b.schedule(w.holder())
        .unwrap()
        .cancel(*claimed.reservation())
        .unwrap();
    let t = b.target(claimed.reservation()).unwrap();
    let check = WorkerCheck {
        active: Some(&t),
        ..w.check()
    };
    assert!(
        b.prepare_trial_poll(&claimed, w.request(), &key(11), &check, &w.local)
            .is_err()
    );
    assert!(
        b.recover_dispatch(w.holder(), claimed.intent(), &l.pilot.home, &key(11))
            .is_err()
    );
}

#[tokio::test]
async fn a_lost_dispatch_reply_recovers_without_resending_or_starting() {
    let l = Lab::admitted(2).await;
    let mut w = l.host(0);
    let mut b = w.open();
    let h = w.holder();
    let claimed = w.claim(&mut b);
    let item = claimed.intent();
    let t = b.target(claimed.reservation()).unwrap();
    let ctrl = &l.pilot.home;
    let poll = w.prepare(&mut b, &claimed);
    assert!(
        b.recover_dispatch(h, item, ctrl, &key(h.device[0] + 10))
            .unwrap()
            .is_none()
    );
    assert!(b.recover_dispatch(h, item, ctrl, &key(12)).is_err());
    let decision = ctrl.dispatch_trial(&poll).unwrap();
    let grant = decision
        .decision
        .award
        .as_ref()
        .unwrap()
        .grant
        .body
        .reference();
    b.schedule(h)
        .unwrap()
        .cancel(*claimed.reservation())
        .unwrap();
    assert!(decision.decision.award.is_some());
    let mut altered = decision.clone();
    altered.confirmation.body.dispatch = id(111);
    assert!(b.remember_dispatch(h, item, &altered).is_err());
    assert!(b.remember_dispatch(h, item, &decision).is_err());
    assert!(b.target(claimed.reservation()).unwrap().attempt.is_none());
    drop(b);
    let mut restored = w.open();
    assert_eq!(
        restored
            .recover_dispatch(h, item, ctrl, &key(h.device[0] + 10))
            .unwrap()
            .as_ref(),
        Some(&decision)
    );
    restored.remember_dispatch(h, item, &decision).unwrap();
    assert_eq!(
        restored
            .recover_dispatch(h, item, ctrl, &key(h.device[0] + 10))
            .unwrap(),
        Some(decision)
    );
    assert!(restored.schedule(h).unwrap().close_unused(item).is_err());
    let recovered = restored.target(claimed.reservation()).unwrap();
    assert_eq!(hex::encode(recovered.attempt.unwrap()), grant);
    assert!(t.attempt.is_none() && recovered.unit.is_none());
}

#[tokio::test]
async fn a_denied_usage_sample_survives_reopen_before_claim_or_dispatch() {
    let l = Lab::admitted(1).await;
    let mut w = l.host(0);
    let mut b = w.open();
    let h = w.holder();
    let i = w.propose();
    b.schedule(h).unwrap().grant_intent(&i, &w.check()).unwrap();
    let r = w.source.reservation;
    w.local.observed = Some(r);
    let first = w.local.at;
    let valid = w.profile.clone();
    let mut unlisted = valid.clone();
    unlisted
        .settings
        .insert("worker.daily_minutes".into(), json!(59));
    let tick = |n: u64| Sample {
        unix_ms: first.unix_ms + n as i64,
        monotonic_ms: first.monotonic_ms + n,
        ..first
    };
    let last = || reopened_observation(&l.pilot.nodes[0].local);
    w.local.at = tick(20);
    w.profile = unlisted.clone();
    assert!(b.claim_intent(h, &i, &w.local, &w.check()).is_err());
    assert_eq!(last(), tick(20).unix_ms);
    assert!(b.outstanding().unwrap().is_none());
    w.local.at = tick(19);
    w.profile = valid.clone();
    assert!(w.open().claim_intent(h, &i, &w.local, &w.check()).is_err());
    w.local.at = tick(20);
    let c = w.open().claim_intent(h, &i, &w.local, &w.check()).unwrap();
    let target = b.target(&r).unwrap();
    let try_poll = |w: &Worker| {
        let check = WorkerCheck {
            active: Some(&target),
            ..w.check()
        };
        w.open()
            .prepare_trial_poll(&c, w.request(), &key(11), &check, &w.local)
    };
    w.local.at = tick(35);
    w.profile = unlisted;
    assert!(try_poll(&w).is_err());
    assert_eq!(last(), tick(35).unix_ms);
    w.local.at = tick(34);
    w.profile = valid;
    assert!(try_poll(&w).is_err());
    w.local.at = tick(35);
    assert!(try_poll(&w).is_ok());
}

fn reopened_observation(local: &Local) -> i64 {
    Book::open(local)
        .unwrap()
        .db
        .query_row(
            "SELECT observed FROM accounting WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn a_lost_surrender_answer_keeps_the_intent_until_the_controller_is_reconciled() {
    use crate::setup::reservations::intents::State;
    use hearth_client::managed::{Ending as Outcome, Surrender};
    let mut lab = Lab::admitted(1).await;
    let mut w = lab.host(0);
    let mut book = w.open();
    let holder = w.holder();
    let held = w.claim(&mut book);
    let item = held.intent();
    let poll = w.prepare(&mut book, &held);
    let controller = &lab.pilot.home;
    let reply = controller.dispatch_trial(&poll).unwrap();
    assert!(reply.decision.award.is_some());
    let worker = &mut lab.pilot.nodes[0];
    worker.local = w.local.clone();
    let target = book.target(held.reservation()).unwrap();
    let early = Exit {
        target,
        ending: Ending::NeverStarted,
        proof: [71; 32],
    };
    {
        let mut source = evidence::custodian(worker, early);
        assert!(book.record_exit(held.reservation(), &source).is_err());
        assert!(book.hand_back(held.reservation(), &mut source).is_err());
    }
    book.schedule(holder)
        .unwrap()
        .cancel(*held.reservation())
        .unwrap();
    assert_eq!(
        book.recover_dispatch(holder, item, controller, &key(holder.device[0] + 10))
            .unwrap()
            .as_ref(),
        Some(&reply)
    );
    assert!(
        book.record_exit(held.reservation(), &evidence::custodian(worker, early))
            .is_err()
    );
    let proof = evidence::returned(
        &mut book,
        worker,
        &reply.decision,
        Outcome::NoStart,
        String::new(),
        now(),
    );
    let receipt = book
        .verified_return(&poll.request, &reply.decision, &proof, now())
        .unwrap();
    let release = Surrender {
        grant: proof.body.grant.clone(),
        handback: proof.body.reference(),
        issued: now(),
    }
    .sign(&key(11))
    .unwrap();
    assert!(
        book.retain_surrender(holder, item, &proof, &release)
            .is_err()
    );
    let mut schedule = book.schedule(holder).unwrap();
    schedule.acknowledge(*held.reservation(), receipt).unwrap();
    assert!(schedule.close_unpolled(item, &receipt).is_err());
    book.retain_surrender(holder, item, &proof, &release)
        .unwrap();
    assert!(controller.reconcile_own(&proof, Some(&release)).unwrap());
    drop(book);
    let mut book = w.open();
    let mut next = w.source.clone();
    next.reservation.ticket = [81; 16];
    next.reservation.epoch += 1;
    assert!(
        book.propose_trial(holder, next.clone(), &w.check())
            .is_err()
    );
    assert_eq!(
        book.schedule(holder).unwrap().observe_intent(item).unwrap(),
        State::Released
    );
    book.settle_surrender(holder, item, controller, &key(holder.device[0] + 10))
        .unwrap();
    assert_eq!(
        book.schedule(holder).unwrap().observe_intent(item).unwrap(),
        State::Closed
    );
    let fresh = book.propose_trial(holder, next, &w.check()).unwrap();
    book.settle_surrender(holder, item, controller, &key(holder.device[0] + 10))
        .unwrap();
    assert!(book.pending_intent(holder).unwrap().as_ref() == Some(&fresh));
}

#[tokio::test]
async fn an_unused_poll_needs_a_confirmed_negative_reply_before_return() {
    use hearth_client::managed::Outcome;
    let mut lab = Lab::admitted(1).await;
    let mut w = lab.host(0);
    let mut book = w.open();
    let held = w.claim(&mut book);
    let item = held.intent();
    let h = w.holder();
    let poll = w.prepare(&mut book, &held);
    let ctrl = &lab.pilot.home;
    ctrl.withdraw_permission(&w.source.policy.host, &w.source.offer().unwrap())
        .unwrap();
    let answer = ctrl.dispatch_trial(&poll).unwrap();
    assert_eq!(answer.decision.answer.body.outcome, Outcome::Refused);
    book.schedule(h)
        .unwrap()
        .cancel(*held.reservation())
        .unwrap();
    assert!(book.remember_dispatch(h, item, &answer).is_err());
    let target = book.target(held.reservation()).unwrap();
    let exit = Exit {
        target,
        ending: Ending::NeverStarted,
        proof: [71; 32],
    };
    let node = &mut lab.pilot.nodes[0];
    node.local = w.local.clone();
    let mut source = evidence::custodian(node, exit);
    assert!(book.record_exit(held.reservation(), &source).is_err());
    assert!(book.hand_back(held.reservation(), &mut source).is_err());
    assert_eq!(
        book.recover_dispatch(h, item, ctrl, &key(h.device[0] + 10))
            .unwrap(),
        Some(answer)
    );
    book.record_exit(held.reservation(), &source).unwrap();
    let receipt = book.hand_back(held.reservation(), &mut source).unwrap();
    let mut schedule = book.schedule(h).unwrap();
    schedule.acknowledge(*held.reservation(), receipt).unwrap();
    assert!(schedule.close_unpolled(item, &receipt).is_err());
    book.schedule(h)
        .unwrap()
        .close_unassigned(item, &receipt)
        .unwrap();
    assert!(w.open().pending_intent(h).unwrap().is_none());
}

#[tokio::test]
async fn the_shorter_signed_hold_must_still_fit_the_latest_local_sample() {
    let lab = Lab::admitted(1).await;
    let mut w = lab.host(0);
    let mut book = w.open();
    let claimed = w.claim(&mut book);
    let target = book.target(claimed.reservation()).unwrap();
    let request = w.request();
    let shorten = |remaining: i64| {
        let mut hold = request.hold.body.clone();
        hold.expires = hold.issued + remaining;
        let hold = hold.sign(&key(21)).unwrap();
        let mut poll = request.poll.body.clone();
        poll.hold = hold.body.reference();
        Request {
            hold,
            poll: poll.sign(&key(11)).unwrap(),
        }
    };
    w.local.at.unix_ms += 20;
    w.local.at.monotonic_ms += 20;
    w.local.at.error_ms = 3;
    let check = WorkerCheck {
        active: Some(&target),
        ..w.check()
    };
    let minimum = i64::try_from(w.source.minimum_ms().unwrap().get()).unwrap();
    let mut prepare = |n| book.prepare_trial_poll(&claimed, shorten(n), &key(11), &check, &w.local);
    ENDORSEMENTS.with(|n| n.set(0));
    for n in [minimum + 22, minimum + 23] {
        assert!(prepare(n).is_err());
        ENDORSEMENTS.with(|n| assert_eq!(n.get(), 0));
    }
    let ready = prepare(minimum + 24).unwrap();
    ENDORSEMENTS.with(|n| assert_eq!(n.get(), 1));
    let mut later = w.local.clone();
    later.at.unix_ms += 1;
    later.at.monotonic_ms += 1;
    assert!(
        later
            .endorse(claimed.intent(), &ready.claim, &ready.request)
            .is_none()
    );
}
