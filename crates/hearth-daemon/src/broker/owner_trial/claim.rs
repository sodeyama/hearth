use super::{
    journal::{Journal, Time},
    registry::Lab,
    wire::{Authority, Grant, Record, Signed},
    worker::Worker,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claim {
    pub grant: String,
    pub instance: String,
    pub reservation: String,
    pub serial: u64,
    pub at: i64,
}

impl Claim {
    pub fn matches(&self, g: &Grant, instance: &str) -> bool {
        self.grant == g.reference()
            && self.reservation == g.reservation
            && self.instance == instance
            && (g.issued..g.expires).contains(&self.at)
    }
}

impl Journal {
    pub fn history(&self, grant: &Signed<Grant>, pin: &Authority) -> Option<&str> {
        let g = &grant.body;
        if !grant.verify(&pin.controller) {
            return None;
        }
        let issue = self.issues.get(&g.lease)?;
        if issue.grant.as_ref() != Some(grant) || !issue.request.agrees(g) || issue.at != g.issued {
            return None;
        }
        let job = &issue.request.job;
        let plan = self.orders.get(job)?;
        let order = &plan.proof.body;
        let entry = self.offers.get(&g.offer)?;
        let reservation = self.reservations.get(&g.reservation)?;
        let attempt = self
            .issues
            .values()
            .filter(|i| {
                i.request.job == *job
                    && i.request.shard == g.shard
                    && i.serial <= issue.serial
                    && i.grant.is_some()
            })
            .count();
        if !self.witnessed(entry, issue.serial, g.issued)
            || plan.serial >= issue.serial
            || !plan.verified(pin, self)
            || order.job != *job
            || g.order != order.reference()
            || !order.offers.contains(&g.offer)
            || g.issued < plan.recorded
            || g.expires > order.expires
            || g.attempt as usize != attempt
            || entry.retired.is_some_and(|s| s <= issue.serial)
            || !reservation.covers(entry, g, issue.serial)
        {
            return None;
        }
        Some(job)
    }

    pub fn live(&self, db: &Connection, lab: &Lab, grant: &Signed<Grant>) -> Option<&str> {
        let g = &grant.body;
        self.current(db, lab, &g.offer)?;
        if self.issues.get(&g.lease)?.serial <= self.fence {
            return None;
        }
        self.deliverable(db, lab, grant)
    }

    pub fn deliverable(&self, db: &Connection, lab: &Lab, grant: &Signed<Grant>) -> Option<&str> {
        let job = self.history(grant, &lab.pin)?;
        let g = &grant.body;
        let issue = self.issues.get(&g.lease)?;
        let hold = self.reservations.get(&g.reservation)?;
        let row = self.offers.get(&g.offer)?;
        if !self.online
            || !self.keys.approved(&row.proof.body, self.serial)
            || row.retired.is_some()
            || issue.serial <= self.block_results
            || !row.authorized(db, lab, self.now.wall)
            || !(g.issued..g.expires).contains(&self.now.wall)
            || !hold.covers(row, g, self.serial)
            || hold.held_until != g.expires
        {
            return None;
        }
        Some(job)
    }
}

impl Worker {
    pub fn claim(&self, lab: &Lab, grant: &Signed<Grant>, at: Time) -> Option<String> {
        let pin = &self.witness.pin;
        if !grant.verify(&pin.controller) {
            return None;
        }
        let g = &grant.body;
        lab.step(at, "launch", |j, db| {
            let job = j.live(db, lab, grant)?.to_owned();
            if j.claims.contains_key(&g.lease) || j.history(grant, pin)? != job {
                return None;
            }
            let row = j.offers.get(&g.offer)?;
            let hold = j.reservations.get(&g.reservation)?;
            if self.witness != row.witness
                || !self.matches(&row.proof)
                || !hold.covers(row, g, j.serial)
            {
                return None;
            }
            let claim = Claim {
                grant: g.reference(),
                instance: self.instance.clone(),
                reservation: g.reservation.clone(),
                serial: j.serial,
                at: at.wall,
            };
            if !claim.matches(g, &self.instance) {
                return None;
            }
            j.claims.insert(g.lease.clone(), claim);
            Some(job)
        })
    }
}

#[test]
fn one_claim_wins_and_the_controller_cannot_send_it_to_another_worker() {
    use super::{
        allocation::Request, journal::time, registry::START, reservation::Token, wire::id,
    };
    let home = Lab::new();
    let mut a = Worker::enroll(&home, 1, 1, 1, START);
    let mut b = Worker::enroll(&home, 2, 1, 2, START);
    let at = time(0);
    let first = home.consent(&mut a, 1, 1, at);
    let second = home.consent(&mut b, 2, 2, at);
    let job = home.order(4, &[&first, &second], at);
    home.submit(&job, at).unwrap();
    let token = Token::new(3, &first, 1, at, time(60));
    assert!(home.reserve(&token, at));
    let granted = home.allocate(&Request::new(&token, &job, 1), at).unwrap();
    assert_eq!(b.claim(&home, &granted, at), None);
    let mut altered = granted.body.clone();
    altered.offer = second.body.reference();
    let wrong = altered.sign(home.broker.control_key.as_ref().unwrap());
    assert!(wrong.verify(&home.pin.controller));
    assert_eq!(b.claim(&home, &wrong, at), None);
    std::thread::scope(|scope| {
        let attempts = (0..2)
            .map(|_| scope.spawn(|| a.claim(&home, &granted, at)))
            .collect::<Vec<_>>();
        let claimed = attempts
            .into_iter()
            .filter_map(|task| task.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(claimed, [id(4)]);
    });
    let saved = home.snapshot();
    let claim = &saved.claims[&token.lease];
    assert!(claim.serial > saved.issues[&token.lease].serial);
    assert!(claim.matches(&granted.body, &a.instance));
    assert!(a.claim(&home, &granted, time(1)).is_none());
}
