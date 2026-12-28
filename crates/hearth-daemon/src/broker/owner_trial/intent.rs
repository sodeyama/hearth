use super::{
    journal::{Journal, Time},
    registry::Lab,
    wire::{Offer, Record, Signed},
    worker::Worker,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct Intent {
    pub serial: u64,
    pub reference: String,
    pub fence: u64,
}

impl Lab {
    pub fn prepare(&self, worker: &mut Worker, number: u32, at: Time) -> Signed<Offer> {
        self.step(at, "consent", |j, _| {
            worker.consent = worker.consent.max(u32::try_from(j.serial).ok()?);
            let proof = worker.propose(number, at.wall);
            let key = proof.body.target.caller();
            let intent = Intent {
                serial: j.serial,
                reference: proof.body.reference(),
                fence: j.fence,
            };
            j.intents.insert(key, intent);
            Some(proof)
        })
        .unwrap()
    }
}

impl Journal {
    pub fn prepared(&self, offer: &Offer) -> bool {
        self.intents
            .get(&offer.target.caller())
            .is_some_and(|intent| {
                intent.reference == offer.reference()
                    && intent.fence == self.fence
                    && intent.serial > self.fence
                    && intent.serial < self.serial
            })
    }
}

#[test]
fn intent_created_during_suspension_is_ineligible_after_reinstatement() {
    use super::{consent::Slot, journal::time, registry::START};
    let lab = Lab::new();
    let mut worker = Worker::enroll(&lab, 1, 1, 1, START);
    worker.report(&lab, START).unwrap();
    let t = time(0);
    lab.suspend(true, t);
    let suspended = lab.prepare(&mut worker, 3, t);
    let held = lab.order(8, &[&suspended], t);
    lab.suspend(false, t);
    assert!(worker.matches(&suspended));
    assert!(
        lab.admit(&worker, &suspended, Slot { pool: 1, slot: 0 }, t)
            .is_none()
    );
    assert!(lab.submit(&held, t).is_none());
}

#[test]
fn an_unregistered_offer_cannot_cross_a_same_second_veto() {
    use super::{consent::Slot, journal::time, registry::START};
    for suspend in [true, false] {
        let lab = Lab::new();
        let mut worker = Worker::enroll(&lab, 1, 1, 1, START);
        worker.report(&lab, START).unwrap();
        let t = time(0);
        let signed = lab.prepare(&mut worker, 1, t);
        let delayed = lab.order(1, &[&signed], t);
        if suspend {
            lab.suspend(true, t);
            lab.suspend(false, t);
        } else {
            lab.interrupt(t);
            assert!(lab.reconcile(t));
        }
        assert!(worker.matches(&signed));
        assert!(
            lab.admit(&worker, &signed, Slot { pool: 1, slot: 0 }, t)
                .is_none()
        );
        assert!(lab.submit(&delayed, t).is_none());
        let fresh = lab.consent(&mut worker, 2, 1, t);
        assert!(fresh.body.consent > signed.body.consent);
        assert!(lab.submit(&lab.order(2, &[&fresh], t), t).is_some());
    }
}
