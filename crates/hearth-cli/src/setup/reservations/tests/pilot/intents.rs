use super::*;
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
           ("worker.runtimes".into(),json!([{"runner":"mlx-lm","reference":source.policy.runtime}])),
           ("worker.primitives".into(),json!(["eval.shard"])),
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
