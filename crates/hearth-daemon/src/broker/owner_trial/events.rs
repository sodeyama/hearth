use super::{
    journal::{Journal, Time},
    registry::Lab,
    wire::Offer,
    worker::Worker,
};
use crate::store;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct Gate {
    pub barrier: u32,
    pub instance: String,
    pub locked: bool,
    pub expired_consent: u32,
}

impl Gate {
    pub fn permits(&self, offer: &Offer) -> bool {
        !self.locked
            && self.barrier == offer.barrier
            && self.instance == offer.instance
            && offer.consent > self.expired_consent
    }
}

impl Lab {
    pub fn suspend(&self, active: bool, at: Time) {
        self.decision(at, "membership", |j, db| {
            let mut member = store::member(db, &self.pin.owner).ok()??;
            member.account.suspended = active;
            store::save_member(db, &member).ok()?;
            j.fence = j.serial;
            if active {
                j.block_results = j.serial
            }
            Some(())
        })
        .unwrap();
    }
}

impl Worker {
    fn persist(&self, lab: &Lab, at: Time, lock: Option<bool>) {
        let target = &self.witness.pairing.target;
        let key = target.caller();
        lab.transact(|db| {
            let mut j = Journal::load(db);
            let reliable = j.advance(at);
            let past = j.gates.get(&key);
            assert!(past.is_none_or(|g| g.barrier < self.barrier));
            let locked = if reliable {
                lock.unwrap_or_else(|| past.is_some_and(|g| g.locked))
            } else {
                true
            };
            let expired = self.consent.max(past.map_or(0, |g| g.expired_consent));
            for prior in j.offers.values_mut() {
                if prior.proof.body.target == *target && prior.retired.is_none() {
                    prior.retired = Some(j.serial)
                }
            }
            j.gates.insert(
                key,
                Gate {
                    barrier: self.barrier,
                    instance: self.instance.clone(),
                    locked,
                    expired_consent: expired,
                },
            );
            j.save(db, "local barrier");
        })
    }

    pub fn emergency(&mut self, lab: &Lab, at: Time) {
        self.barrier = self.barrier.checked_add(1).unwrap();
        self.persist(lab, at, Some(true))
    }
    pub fn unlock(&mut self, lab: &Lab, at: Time) {
        self.barrier = self.barrier.checked_add(1).unwrap();
        self.persist(lab, at, Some(false))
    }
    pub fn replace_instance(&mut self, lab: &Lab, instance: String, at: Time) {
        self.instance = instance;
        self.barrier = self.barrier.checked_add(1).unwrap();
        self.persist(lab, at, None)
    }
    pub fn synchronize(&mut self, lab: &Lab, at: Time) -> Option<()> {
        if !lab.snapshot().online {
            return None;
        }
        let reply = self.report(lab, at.wall)?;
        if reply.revoked {
            return None;
        }
        if reply.stop_revision > self.closed {
            self.observe(&reply);
            self.persist(lab, at, None);
            let saved = self.report(lab, at.wall)?;
            if saved.revoked || saved.stop_revision != self.closed {
                return None;
            }
        }
        Some(())
    }
}

#[test]
fn membership_and_reservation_vetoes_remain_visible_during_an_outage() {
    use super::wire::id;
    use super::{
        allocation::Request, journal::time, outbox::Outbox, registry::START, reservation::Token,
    };
    use hearth_client::device::{Command, Scope};
    for event in ["suspend", "reservation", "stop"] {
        let home = Lab::new();
        let t = time(0);
        let mut w = Worker::enroll(&home, 1, 1, 1, START);
        let offer = home.consent(&mut w, 1, 1, t);
        let job = home.order(1, &[&offer], t);
        home.submit(&job, t).unwrap();
        let token = Token::new(1, &offer, 1, t, time(60));
        assert!(home.reserve(&token, t));
        let grant = home.allocate(&Request::new(&token, &job, 1), t).unwrap();
        let d = tempfile::tempdir().unwrap();
        let spool = Outbox::open(&d.path().join("worker.db"));
        spool.run(&w, &home, &grant, t).unwrap();
        home.interrupt(t);
        match event {
            "suspend" => {
                home.suspend(true, t);
                home.suspend(false, t);
            }
            "reservation" => home.lose(&token.id, t).unwrap(),
            _ => {
                home.control(
                    Command::Stop {
                        request_id: id(80),
                        scope: Scope::All,
                    },
                    START,
                );
            }
        }
        assert!(!home.snapshot().online);
        assert!(home.reconcile(t));
        assert!(spool.send(&w, &home, &token.lease, t).is_none(), "{event}");
        assert_eq!(spool.queued(), 1);
        assert!(home.snapshot().results.is_empty());
    }
}

#[test]
fn a_remote_update_cannot_clear_a_local_emergency_or_extend_consent() {
    use super::{consent::Slot, journal::time, registry::START, wire::id};
    use hearth_client::device::{Command, Scope};
    let lab = Lab::new();
    let mut worker = Worker::enroll(&lab, 1, 1, 1, START);
    let t = time(0);
    let first = lab.consent(&mut worker, 1, 1, t);
    let outstanding = lab.order(1, &[&first], t);
    lab.interrupt(t);
    worker.emergency(&lab, t);
    assert!(worker.synchronize(&lab, t).is_none());
    lab.reconcile(t);
    lab.control(
        Command::Stop {
            request_id: id(20),
            scope: Scope::All,
        },
        START,
    );
    worker.synchronize(&lab, t).unwrap();
    worker.replace_instance(&lab, id(4), t);
    let stale = lab.prepare(&mut worker, 2, t);
    assert!(
        lab.admit(&worker, &stale, Slot { pool: 1, slot: 0 }, t)
            .is_none()
    );
    worker.unlock(&lab, t);
    assert!(
        lab.admit(&worker, &stale, Slot { pool: 1, slot: 0 }, t)
            .is_none()
    );
    assert!(lab.submit(&outstanding, t).is_none());
    let next = lab.consent(&mut worker, 3, 1, t);
    let delayed = lab.order(2, &[&next], t);
    lab.suspend(true, t);
    assert!(lab.submit(&delayed, t).is_none());
    lab.suspend(false, t);
    assert!(lab.submit(&delayed, t).is_none());
    let last = lab.consent(&mut worker, 4, 1, t);
    lab.submit(&lab.order(3, &[&last], t), t).unwrap();
}
