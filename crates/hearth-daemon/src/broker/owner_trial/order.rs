use super::{
    consent::Slot,
    journal::{Journal, Time},
    registry::Lab,
    wire::{Authority, Offer, Order, RUNTIME, Record, Signed, id},
    worker::Worker,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub proof: Signed<Order>,
    pub serial: u64,
    pub recorded: i64,
}

impl Plan {
    pub fn verified(&self, pin: &Authority, j: &Journal) -> bool {
        let order = &self.proof.body;
        if order.authority != *pin
            || !self.proof.verify(&pin.member)
            || !(order.issued..order.expires).contains(&self.recorded)
        {
            return false;
        }
        let mut previous = None;
        for key in &order.offers {
            let Some(row) = j.offers.get(key) else {
                return false;
            };
            let offer = &row.proof.body;
            if !j.keys.approved(offer, row.serial)
                || !row.verified(pin)
                || row.serial >= self.serial
                || row.retired.is_some_and(|s| s <= self.serial)
                || offer.reference() != *key
                || row.recorded > order.issued
                || offer.expires < order.expires
                || previous.is_some_and(|last: &str| last >= offer.target.id.as_str())
            {
                return false;
            }
            previous = Some(&offer.target.id);
        }
        true
    }
}

impl Lab {
    pub fn consent(&self, worker: &mut Worker, number: u32, pool: u32, at: Time) -> Signed<Offer> {
        worker.report(self, at.wall).unwrap();
        let offer = self.prepare(worker, number, at);
        self.admit(worker, &offer, Slot { pool, slot: 0 }, at)
            .unwrap();
        offer
    }
    pub fn order(&self, job: u32, selection: &[&Signed<Offer>], at: Time) -> Signed<Order> {
        let mut choices = selection.to_vec();
        choices.sort_by_key(|o| &o.body.target.id);
        Order {
            authority: self.pin.clone(),
            job: id(job),
            runtime: RUNTIME.into(),
            tasks: 4,
            limit: u32::try_from(selection.len()).unwrap(),
            issued: at.wall,
            expires: selection
                .iter()
                .map(|o| o.body.expires)
                .min()
                .unwrap_or(at.wall),
            offers: choices.iter().map(|o| o.body.reference()).collect(),
        }
        .sign(&self.member)
    }
    pub fn submit(&self, order: &Signed<Order>, at: Time) -> Option<String> {
        if order.body.authority != self.pin || !order.verify(&self.pin.member) {
            return None;
        }
        let doc = &order.body;
        self.step(at, "order", |j, db| {
            if let Some(known) = j.orders.get(&doc.job) {
                return (known.proof == *order).then(|| doc.reference());
            }
            let plan = Plan {
                proof: order.clone(),
                recorded: at.wall,
                serial: j.serial,
            };
            if !plan.verified(&self.pin, j)
                || doc
                    .offers
                    .iter()
                    .any(|key| j.current(db, self, key).is_none())
            {
                return None;
            }
            j.orders.insert(doc.job.clone(), plan);
            Some(doc.reference())
        })
    }
}

#[test]
fn a_job_id_cannot_change_its_audience_even_in_the_same_second() {
    use super::{journal::time, registry::START};
    let lab = Lab::new();
    let now = time(0);
    let mut a = Worker::enroll(&lab, 1, 1, 1, START);
    let mut b = Worker::enroll(&lab, 2, 1, 2, START);
    let first = lab.consent(&mut a, 1, 1, now);
    let second = lab.consent(&mut b, 2, 2, now);
    let empty = lab.order(1, &[], now);
    assert!(lab.submit(&empty, now).is_none());
    let duplicate = lab.order(1, &[&first, &first], now);
    assert!(lab.submit(&duplicate, now).is_none());
    let both = lab.order(1, &[&second, &first], now);
    let mut reversed = both.body.clone();
    reversed.offers.reverse();
    assert!(lab.submit(&reversed.sign(&lab.member), now).is_none());
    let earlier = lab.order(1, &[&first], now);
    let changed = lab.order(2, &[&first], now);
    let original = lab.submit(&earlier, now).unwrap();
    assert!(lab.submit(&both, now).is_none());
    let proof = lab.snapshot().orders[&id(1)].serial;
    lab.interrupt(now);
    lab.reconcile(now);
    assert_eq!(lab.submit(&earlier, now), Some(original));
    assert_eq!(lab.snapshot().orders[&id(1)].serial, proof);
    assert!(lab.submit(&changed, now).is_none());
}
