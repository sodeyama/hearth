use super::{
    journal::Time,
    registry::{Lab, START, Witness},
    wire::Offer,
};
use hearth_client::{auth::sha256_hex, device::Target};
use hearth_core::validate_public_key;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub target: Target,
    pub pairing: String,
    pub execution: String,
}

impl Card {
    pub fn read(w: &Witness, execution: &str) -> Self {
        Self {
            target: w.pairing.target.clone(),
            pairing: w.pairing.fingerprint(),
            execution: sha256_hex(execution.as_bytes()),
        }
    }
    pub fn matches(&self, offer: &Offer) -> bool {
        self.target == offer.target
            && self.pairing == offer.fingerprint
            && self.execution == sha256_hex(offer.execution.as_bytes())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct History {
    approved: BTreeMap<String, (u64, Card)>,
    reserved: BTreeSet<String>,
}

impl History {
    pub fn remember(&mut self, db: &Connection, home: &Lab) {
        let mut keys=db.prepare("SELECT public_key FROM members UNION SELECT device_key FROM owner_devices
          UNION SELECT viewer_key FROM display_grants UNION SELECT worker_key FROM leases WHERE worker_key IS NOT NULL").unwrap();
        for key in keys.query_map([], |r| r.get::<_, String>(0)).unwrap() {
            self.reserved.insert(key.unwrap());
        }
        self.reserved.insert(home.pin.controller.clone());
        self.reserved.extend(
            home.broker
                .config()
                .peers
                .iter()
                .map(|p| p.public_key.clone()),
        );
    }
    pub fn approved(&self, offer: &Offer, serial: u64) -> bool {
        !self.reserved.contains(&offer.execution)
            && self
                .approved
                .get(&offer.target.caller())
                .is_some_and(|(at, card)| *at < serial && card.matches(offer))
    }
}

impl Lab {
    pub fn verify_card(&self, control: &Witness, execution: &str, seen: Card, at: i64) -> bool {
        if seen != Card::read(control, execution) || validate_public_key(execution).is_err() {
            return false;
        }
        let Some(elapsed) = at.checked_sub(START) else {
            return false;
        };
        self.step(Time { wall: at, elapsed }, "verify keys", |j, db| {
            control.admitted(db, &self.pin)?;
            if j.keys.reserved.contains(execution) {
                return None;
            }
            let key = seen.target.caller();
            if let Some((_, card)) = j.keys.approved.get(&key) {
                return (*card == seen).then_some(());
            }
            if j.keys
                .approved
                .values()
                .any(|(_, card)| card.execution == seen.execution)
            {
                return None;
            }
            j.keys.approved.insert(key, (j.serial, seen));
            Some(())
        })
        .is_some()
    }
}

#[test]
fn an_offer_cannot_confirm_its_own_key_or_borrow_a_retired_viewer() {
    use super::{consent::Slot, journal::time, wire::id, worker::Worker};
    use hearth_core::SecretKey;
    let home = Lab::new();
    let mut w = Worker::enroll(&home, 1, 1, 1, START);
    w.report(&home, START).unwrap();
    let other = SecretKey::from_seed([120; 32]);
    let trusted = Card::read(&w.witness, &w.execution.public_key());
    assert!(!home.verify_card(&w.witness, &other.public_key(), trusted, START));
    w.execution = other;
    let offer = home.prepare(&mut w, 2, time(0));
    assert!(w.matches(&offer));
    assert!(
        home.admit(&w, &offer, Slot { pool: 1, slot: 0 }, time(0))
            .is_none()
    );
    let viewer = SecretKey::from_seed([121; 32]).public_key();
    home.step(time(0), "previous viewer", |j, _| {
        Some(j.keys.reserved.insert(viewer.clone()))
    })
    .unwrap();
    let pair = home.enroll(
        Target {
            id: id(3),
            generation: 1,
        },
        &SecretKey::from_seed([122; 32]),
        300,
        START,
    );
    assert!(!home.verify_card(&pair, &viewer, Card::read(&pair, &viewer), START));
    let valid = SecretKey::from_seed([123; 32]).public_key();
    assert!(home.verify_card(&pair, &valid, Card::read(&pair, &valid), START));
}
