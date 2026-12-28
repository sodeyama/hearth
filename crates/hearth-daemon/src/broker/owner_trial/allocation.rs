use super::{
    journal::{Journal, Time},
    registry::Lab,
    reservation::Token,
    wire::{Grant, Order, Record, Signed},
};
use crate::store;
use hearth_core::names::is_lower_hex;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub lease: String,
    pub job: String,
    pub order: String,
    pub offer: String,
    pub shard: u32,
    pub reservation: String,
}

impl Request {
    pub fn new(token: &Token, order: &Signed<Order>, shard: u32) -> Self {
        Self {
            lease: token.lease.clone(),
            job: order.body.job.clone(),
            order: order.body.reference(),
            offer: token.offer.clone(),
            shard,
            reservation: token.id.clone(),
        }
    }
    pub fn agrees(&self, g: &Grant) -> bool {
        g.order == self.order
            && g.offer == self.offer
            && g.lease == self.lease
            && g.shard == self.shard
            && g.reservation == self.reservation
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub request: Request,
    pub grant: Option<Signed<Grant>>,
    pub serial: u64,
    pub at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Conflict,
    Refused,
    Unavailable,
}

impl Journal {
    fn next_grant(&self, db: &Connection, lab: &Lab, r: &Request) -> Option<Signed<Grant>> {
        let plan = self.orders.get(&r.job)?;
        let order = &plan.proof.body;
        let now = self.now.wall;
        if !plan.verified(&lab.pin, self)
            || plan.serial <= self.fence
            || order.job != r.job
            || order.reference() != r.order
            || !order.offers.contains(&r.offer)
            || !(order.issued..order.expires).contains(&now)
            || r.shard >= order.tasks
        {
            return None;
        }
        let entry = self.current(db, lab, &r.offer)?;
        let hold = self.reservations.get(&r.reservation)?;
        if now >= hold.held_until {
            return None;
        }
        let mut active = store::active_leases_of(db, &lab.pin.owner).ok()?;
        let mut job_active = 0u32;
        let mut attempt = 1u32;
        for prior in self.issues.values() {
            let Some(signed) = &prior.grant else { continue };
            let grant = &signed.body;
            let finished = self
                .reservations
                .get(&grant.reservation)?
                .released
                .is_some();
            if r.job == prior.request.job && r.shard == grant.shard {
                if finished || now < grant.expires {
                    return None;
                }
                attempt = attempt.checked_add(1)?;
            }
            if finished || grant.expires <= now {
                continue;
            }
            let assigned = self.offers.get(&grant.offer)?;
            if entry.slot == assigned.slot
                || entry.proof.body.target.id == assigned.proof.body.target.id
            {
                return None;
            }
            active = active.checked_add(1)?;
            if r.job == prior.request.job {
                job_active = job_active.checked_add(1)?
            }
        }
        if active >= lab.broker.config().policy.max_leases_per_worker || job_active >= order.limit {
            return None;
        }
        let expires = now
            .checked_add(60)?
            .min(order.expires)
            .min(hold.token.expires);
        if expires.checked_sub(now)? < 2 {
            return None;
        }
        let g = Grant {
            lease: r.lease.clone(),
            order: r.order.clone(),
            offer: r.offer.clone(),
            shard: r.shard,
            attempt,
            reservation: r.reservation.clone(),
            issued: now,
            expires,
        };
        if !g.valid() || !r.agrees(&g) || !hold.covers(entry, &g, self.serial) {
            return None;
        }
        Some(g.sign(lab.broker.control_key.as_ref()?))
    }
}

impl Lab {
    pub fn allocate(&self, r: &Request, at: Time) -> Result<Signed<Grant>, Failure> {
        if !is_lower_hex(&r.lease, 32) {
            return Err(Failure::Conflict);
        }
        self.step(at, "allocation", |j, db| {
            if let Some(prior) = j.issues.get(&r.lease) {
                return Some(if prior.request == *r {
                    prior.grant.clone().ok_or(Failure::Refused)
                } else {
                    Err(Failure::Conflict)
                });
            }
            let grant = j.next_grant(db, self, r);
            if let Some(g) = &grant {
                j.reservations.get_mut(&r.reservation)?.held_until = g.body.expires;
            }
            j.issues.insert(
                r.lease.clone(),
                Issue {
                    request: r.clone(),
                    grant: grant.clone(),
                    serial: j.serial,
                    at: at.wall,
                },
            );
            Some(grant.ok_or(Failure::Refused))
        })
        .unwrap_or(Err(Failure::Unavailable))
    }
}

#[test]
fn the_first_allocation_decision_is_final_including_refusals() {
    use super::{journal::time, registry::START, worker::Worker};
    let lab = Lab::new();
    let mut a = Worker::enroll(&lab, 1, 1, 1, START);
    let mut b = Worker::enroll(&lab, 2, 1, 2, START);
    let t = time(0);
    let first = lab.consent(&mut a, 1, 1, t);
    let second = lab.consent(&mut b, 2, 2, t);
    let one = lab.order(1, &[&first], t);
    lab.submit(&one, t).unwrap();
    let excluded = Token::new(1, &second, 2, t, time(4));
    assert!(lab.reserve(&excluded, t));
    assert_eq!(
        lab.allocate(&Request::new(&excluded, &one, 1), t),
        Err(Failure::Refused)
    );
    let token = Token::new(2, &first, 1, t, time(4));
    let refused = Request::new(&token, &one, 1);
    assert_eq!(lab.allocate(&refused, t), Err(Failure::Refused));
    assert!(!lab.reserve(&token, t));
    assert_eq!(lab.allocate(&refused, t), Err(Failure::Refused));
    let token = Token::new(3, &first, 1, time(4), time(100));
    assert!(lab.reserve(&token, time(4)));
    let request = Request::new(&token, &one, 1);
    let lease = lab.allocate(&request, time(4)).unwrap();
    assert_eq!(lease.body.expires, time(64).wall);
    assert_eq!(lease.body.attempt, 1);
    assert_eq!(
        lab.allocate(
            &Request {
                shard: 2,
                ..request.clone()
            },
            time(4)
        ),
        Err(Failure::Conflict)
    );
    lab.lose(&token.id, time(5)).unwrap();
    assert!(!lab.reserve(&Token::new(4, &first, 1, time(5), time(10)), time(5)));
    a.report(&lab, time(64).wall).unwrap();
    let retry = Token::new(4, &first, 1, time(64), time(70));
    assert!(lab.reserve(&retry, time(64)));
    let next = lab
        .allocate(&Request::new(&retry, &one, 1), time(64))
        .unwrap();
    assert_eq!(next.body.attempt, 2);
    assert_eq!(lab.allocate(&request, time(65)), Ok(lease));
}
