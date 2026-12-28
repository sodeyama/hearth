use super::{
    journal::Time,
    registry::{Lab, START, Witness},
    wire::Offer,
};
use hearth_client::{auth::sha256_hex, device::Target};
use hearth_core::validate_public_key;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    reserved: BTreeMap<String, u64>,
}

pub fn install(db: &Connection) {
    db.execute_batch("CREATE TABLE trial_execution_keys(value TEXT PRIMARY KEY NOT NULL)")
        .unwrap();
    for (table, column) in [
        ("members", "public_key"),
        ("owner_devices", "device_key"),
        ("display_grants", "viewer_key"),
        ("leases", "worker_key"),
    ] {
        for event in ["INSERT", "UPDATE"] {
            db.execute_batch(&format!(
                "CREATE TRIGGER trial_reserve_{table}_{event} BEFORE {event} ON {table}
                WHEN EXISTS (SELECT 1 FROM trial_execution_keys WHERE value=NEW.{column})
                BEGIN SELECT RAISE(ABORT,'execution key reserved'); END;"
            ))
            .unwrap();
        }
    }
}

impl History {
    pub fn remember(&mut self, db: &Connection, home: &Lab, serial: u64) {
        let mut keys=db.prepare("SELECT public_key FROM members UNION SELECT device_key FROM owner_devices
          UNION SELECT viewer_key FROM display_grants UNION SELECT worker_key FROM leases WHERE worker_key IS NOT NULL").unwrap();
        for key in keys.query_map([], |r| r.get::<_, String>(0)).unwrap() {
            self.reserved.entry(key.unwrap()).or_insert(serial);
        }
        self.reserved
            .entry(home.pin.controller.clone())
            .or_insert(serial);
        for peer in &home.broker.config().peers {
            self.reserved
                .entry(peer.public_key.clone())
                .or_insert(serial);
        }
    }
    pub fn approved(&self, offer: &Offer, serial: u64) -> bool {
        self.reserved
            .get(&offer.execution)
            .is_none_or(|seen| *seen > serial)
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
            if j.keys.reserved.contains_key(execution) {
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
            db.execute("INSERT INTO trial_execution_keys VALUES(?1)", [execution])
                .ok()?;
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
        Some(j.keys.reserved.insert(viewer.clone(), j.serial))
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

#[test]
fn later_role_conflicts_deny_live_use_but_keep_committed_receipts_readable() {
    use super::{
        allocation::Request, journal::time, outbox::Outbox, registry::instant, reservation::Token,
        worker::Worker,
    };
    let mut home = Lab::new();
    let mut w = Worker::enroll(&home, 1, 1, 1, START);
    let key = w.execution.public_key();
    let t = time(0);
    let offer = home.consent(&mut w, 1, 1, t);
    let order = home.order(1, &[&offer], t);
    home.submit(&order, t).unwrap();
    let token = Token::new(1, &offer, 1, t, time(30));
    assert!(home.reserve(&token, t));
    let grant = home.allocate(&Request::new(&token, &order, 0), t).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let spool = Outbox::open(&dir.path().join("pending.db"));
    spool.run(&w, &home, &grant, t).unwrap();
    let first = spool.send(&w, &home, &token.lease, t).unwrap();
    let view = home.snapshot().inspect(&home.pin, &order.body.job).unwrap();
    let identity = hearth_core::Identity::new("github:new", home.pin.guild.clone(), key.clone());
    assert!(home.broker.add_member(identity, instant(START)).is_err());
    home.broker.config.peers[0].public_key = key;
    assert_eq!(spool.send(&w, &home, &token.lease, t), Some(first));
    let current = home.snapshot();
    assert_eq!(current.inspect(&home.pin, &order.body.job), Some(view));
    home.transact(|db| {
        assert!(current.current(db, &home, &grant.body.offer).is_none());
        assert!(current.deliverable(db, &home, &grant).is_none());
    });
}

#[test]
fn a_new_role_collision_blocks_the_first_delivery_of_saved_work() {
    use super::{
        allocation::Request, journal::time, outbox::Outbox, reservation::Token, worker::Worker,
    };
    for conflict in [false, true] {
        let mut home = Lab::new();
        let mut worker = Worker::enroll(&home, 1, 1, 1, START);
        let t = time(0);
        let offer = home.consent(&mut worker, 1, 1, t);
        let plan = home.order(7, &[&offer], t);
        home.submit(&plan, t).unwrap();
        let token = Token::new(1, &offer, 1, t, time(30));
        assert!(home.reserve(&token, t));
        let grant = home.allocate(&Request::new(&token, &plan, 0), t).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let spool = Outbox::open(&dir.path().join("saved.db"));
        spool.run(&worker, &home, &grant, t).unwrap();
        let before = home.snapshot();
        assert!(before.results.is_empty());
        home.transact(|db| assert!(before.deliverable(db, &home, &grant).is_some()));
        let old = home.broker.config.peers[0].public_key.clone();
        if conflict {
            home.broker.config.peers[0].public_key = worker.execution.public_key();
        }
        let actual = spool.send(&worker, &home, &token.lease, time(1));
        assert_eq!(actual.is_none(), conflict);
        home.broker.config.peers[0].public_key = old;
        assert_eq!(spool.send(&worker, &home, &token.lease, time(2)), actual);
        assert_eq!(home.snapshot().results.is_empty(), conflict);
        assert_eq!(spool.queued(), 1);
    }
}
