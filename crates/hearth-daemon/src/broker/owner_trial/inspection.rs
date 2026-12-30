use super::{
    journal::Journal,
    registry::{Lab, instant},
    wire::{Authority, Record},
};
use crate::store;
use rusqlite::types::Value;
use std::collections::BTreeMap;

use super::{
    registry::Witness,
    wire::{Accepted, Answer, Grant, Offer, Order, Signed},
};

#[derive(Debug, PartialEq, Eq)]
pub struct Trace {
    pub identity: Witness,
    pub offer: Signed<Offer>,
    pub grant: Signed<Grant>,
    pub result: Option<(Signed<Answer>, Signed<Accepted>)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub job: String,
    pub order: String,
    pub owner: String,
    pub instruction: Signed<Order>,
    pub attempts: BTreeMap<(u32, u32), Trace>,
    pub provisional: BTreeMap<u32, String>,
}

impl View {
    pub fn show(&self) {
        println!(
            "Isolated owner trial  /  {}  /  {}/4 provisional  /  independent review pending",
            self.job,
            self.provisional.len()
        );
        for ((shard, attempt), item) in &self.attempts {
            let state = if item.result.is_some() {
                "provisional"
            } else {
                "no acceptance"
            };
            println!(
                "  Shard {shard}   attempt {attempt}   {}   {state}",
                item.identity.pairing.target.caller()
            );
        }
    }
}

impl Journal {
    pub fn inspect(&self, pin: &Authority, job: &str) -> Option<View> {
        let order = self.orders.get(job)?;
        if !order.verified(pin, self) || order.proof.body.job != job {
            return None;
        }
        let mut view = View {
            job: job.to_owned(),
            order: order.proof.body.reference(),
            owner: pin.owner.clone(),
            instruction: order.proof.clone(),
            attempts: BTreeMap::new(),
            provisional: BTreeMap::new(),
        };
        for (lease, issue) in &self.issues {
            let Some(grant) = &issue.grant else { continue };
            if issue.request.job != job {
                if grant.body.order == view.order {
                    return None;
                }
                continue;
            }
            if self.history(grant, pin)? != job || grant.body.lease != *lease {
                return None;
            }
            let g = &grant.body;
            let actor = self.offers.get(&g.offer)?;
            let trace = Trace {
                identity: actor.witness.clone(),
                offer: actor.proof.clone(),
                grant: grant.clone(),
                result: self
                    .results
                    .get(lease)
                    .map(|r| (r.proof.clone(), r.acceptance.clone())),
            };
            if view.attempts.insert((g.shard, g.attempt), trace).is_some() {
                return None;
            }
            if let Some(result) = self.results.get(lease) {
                if !result.verified(self, pin, grant)
                    || view
                        .provisional
                        .insert(g.shard, result.proof.body.output.clone())
                        .is_some()
                {
                    return None;
                }
            } else if self.reservations.get(&g.reservation)?.released.is_some() {
                return None;
            }
        }
        Some(view)
    }
}

impl Lab {
    pub fn accounts(&self) -> BTreeMap<&'static str, Vec<Vec<Value>>> {
        self.transact(|db| {
            [
                "members",
                "leases",
                "jobs",
                "shards",
                "escrows",
                "offers",
                "borrowed_leases",
                "account_entries",
                "received_entries",
                "peer_cases",
                "peer_credit",
            ]
            .into_iter()
            .map(|table| {
                let mut query = db
                    .prepare(&format!("SELECT * FROM {table} ORDER BY 1"))
                    .unwrap();
                let n = query.column_count();
                let data = query
                    .query_map([], |row| {
                        (0..n)
                            .map(|i| row.get::<_, Value>(i))
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap();
                (table, data)
            })
            .collect()
        })
    }

    pub fn independent(&self) -> usize {
        let now = instant(self.snapshot().now.wall);
        let map =
            self.transact(|db| store::offers(db, now - chrono::Duration::hours(24), now).unwrap());
        let mut manifest = hearth_core::parse_manifest_toml(include_str!(
            "../../../../../examples/dry-run.hearth.toml"
        ))
        .unwrap();
        manifest.scheduling.min_vram_gb = 8;
        let example = store::Job {
            id: "eligibility-probe".into(),
            requester_id: self.pin.owner.clone(),
            manifest,
            submitted_at: now,
            cancelled: false,
            closed_at: None,
            artifact_sha256: None,
        };
        crate::Broker::judges_of(&self.broker.config, &example, &map).len()
    }
}

#[test]
fn combined_roles_finish_four_tasks_without_creating_auditors_or_receipts() {
    use super::{
        allocation::Request,
        journal::time,
        outbox::Outbox,
        registry::START,
        reservation::Token,
        wire::{id, output},
        worker::Worker,
    };
    let mut lab = Lab::new();
    let before = lab.accounts();
    let mut local = Worker::enroll(&lab, 1, 1, 1, START);
    let offer = lab.consent(&mut local, 1, 1, time(0));
    let order = lab.order(4, &[&offer], time(0));
    let digest = lab.submit(&order, time(0)).unwrap();
    let root = tempfile::tempdir().unwrap();
    let spool = Outbox::open(&root.path().join("worker.db"));
    for index in 0..4 {
        let t = time(i64::from(index));
        let slot = Token::new(index + 1, &offer, 1, t, time(20));
        assert!(lab.reserve(&slot, t));
        let lease = lab
            .allocate(&Request::new(&slot, &order, index), t)
            .unwrap();
        spool.run(&local, &lab, &lease, t).unwrap();
        let ack = spool.send(&local, &lab, &slot.lease, t).unwrap();
        assert!(spool.confirm(&local, &slot.lease, &ack));
    }
    assert_eq!(spool.queued(), 0);
    let first = lab.snapshot().inspect(&lab.pin, &id(4)).unwrap();
    assert_eq!(first.order, digest);
    assert_eq!(first.attempts.len(), 4);
    first.show();
    for i in 0..4 {
        assert_eq!(first.provisional[&i], output(&id(4), i));
    }
    lab.restart(time(4));
    lab.reconcile(time(4));
    assert_eq!(lab.snapshot().inspect(&lab.pin, &id(4)), Some(first));
    assert_eq!(lab.accounts(), before);
    assert_eq!(lab.independent(), 0);
}
