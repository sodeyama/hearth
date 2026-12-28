use super::{
    journal::{Journal, Time},
    registry::{Lab, Witness},
    wire::{Authority, Offer, Record, Signed},
    worker::Worker,
};
use crate::store::devices;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Slot {
    pub pool: u32,
    pub slot: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Enrollment {
    pub proof: Signed<Offer>,
    pub witness: Witness,
    pub slot: Slot,
    pub serial: u64,
    pub recorded: i64,
    pub retired: Option<u64>,
}

impl Enrollment {
    pub fn verified(&self, pin: &Authority) -> bool {
        let p = &self.witness.pairing;
        let o = &self.proof.body;
        &o.authority == pin
            && self.witness.pin == *pin
            && self.witness.authentic()
            && o.target == p.target
            && o.fingerprint == p.fingerprint()
            && o.execution != p.device_key
            && self.proof.verify(&o.execution)
            && self.witness.enrolled <= o.issued
            && (o.issued..o.expires).contains(&self.recorded)
    }
    pub fn authorized(&self, db: &Connection, home: &Lab, t: i64) -> bool {
        let o = &self.proof.body;
        self.verified(&home.pin)
            && (self.recorded..o.expires).contains(&t)
            && self.witness.admitted(db, &home.pin).is_some_and(|d| {
                d.fresh(t) && o.stop == d.stop_revision && d.closed_through == d.stop_revision
            })
            && !devices::taken(db, &o.execution).unwrap_or(true)
            && !home
                .broker
                .config()
                .peers
                .iter()
                .any(|peer| peer.public_key == o.execution)
    }
}

impl Journal {
    pub fn current(&self, db: &Connection, home: &Lab, reference: &str) -> Option<&Enrollment> {
        let row = self.offers.get(reference)?;
        (self.online
            && self.keys.approved(&row.proof.body, self.serial)
            && row.serial > self.fence
            && row.retired.is_none()
            && row.proof.body.reference() == reference
            && row.authorized(db, home, self.now.wall))
        .then_some(row)
    }
}

impl Lab {
    pub fn admit(
        &self,
        worker: &Worker,
        offer: &Signed<Offer>,
        slot: Slot,
        at: Time,
    ) -> Option<String> {
        if !worker.matches(offer) || slot.pool == 0 {
            return None;
        }
        let o = &offer.body;
        let reference = o.reference();
        self.step(at, "offer", |journal, db| {
            if let Some(old) = journal.offers.get(&reference) {
                return (old.proof == *offer && old.slot == slot && old.witness == worker.witness)
                    .then_some(reference);
            }
            let row = Enrollment {
                witness: worker.witness.clone(),
                proof: offer.clone(),
                slot,
                recorded: journal.now.wall,
                serial: journal.serial,
                retired: None,
            };
            if !journal.prepared(o)
                || !journal.keys.approved(o, journal.serial)
                || journal
                    .gates
                    .get(&o.target.caller())
                    .is_some_and(|gate| !gate.permits(o))
                || !row.authorized(db, self, at.wall)
            {
                return None;
            }
            for other in journal.offers.values() {
                let previous = &other.proof.body;
                if o.id == previous.id
                    || previous.execution == o.execution && previous.target != o.target
                    || previous.target == o.target
                        && (o.consent <= previous.consent
                            || o.barrier < previous.barrier
                            || slot != other.slot)
                {
                    return None;
                }
            }
            for old in journal.offers.values_mut() {
                if old.retired.is_none() && old.proof.body.target == o.target {
                    old.retired = Some(journal.serial)
                }
            }
            journal.offers.insert(reference.clone(), row);
            Some(reference)
        })
    }
}

#[test]
fn a_new_offer_cannot_borrow_a_key_or_revive_a_prior_consent() {
    use super::{journal::time, registry::START};
    use hearth_core::SecretKey;
    let home = Lab::new();
    let mut first = Worker::enroll(&home, 1, 1, 1, START);
    let mut other = Worker::enroll(&home, 2, 1, 2, START);
    let first_slot = Slot { pool: 1, slot: 0 };
    let other_slot = Slot { pool: 2, slot: 0 };
    let offer = home.prepare(&mut first, 1, time(0));
    assert!(home.admit(&first, &offer, first_slot, time(0)).is_none());
    first.report(&home, START).unwrap();
    other.report(&home, START).unwrap();
    let r = home.admit(&first, &offer, first_slot, time(0)).unwrap();
    let can_run = |r: &str| home.transact(|db| Journal::load(db).current(db, &home, r).is_some());
    assert!(can_run(&r));
    for seed in [1, 9, 31, 32, 81] {
        other.execution = SecretKey::from_seed([seed; 32]);
        let reused = home.prepare(&mut other, 2, time(0));
        assert!(home.admit(&other, &reused, other_slot, time(0)).is_none());
    }
    other.execution = SecretKey::from_seed([82; 32]);
    let copy = home.prepare(&mut other, 1, time(0));
    assert!(home.admit(&other, &copy, other_slot, time(0)).is_none());
    let second = home.prepare(&mut other, 2, time(0));
    assert!(home.admit(&other, &second, other_slot, time(0)).is_some());
    home.interrupt(time(0));
    assert!(home.reconcile(time(0)));
    assert_eq!(
        home.admit(&first, &offer, first_slot, time(0)).as_deref(),
        Some(r.as_str())
    );
    assert!(!can_run(&r));
    let new = home.prepare(&mut first, 3, time(0));
    let fresh = home.admit(&first, &new, first_slot, time(0)).unwrap();
    assert!(can_run(&fresh));
    assert!(!can_run(&r));
}
