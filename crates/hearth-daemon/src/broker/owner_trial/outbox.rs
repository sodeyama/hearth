use super::{
    journal::Time,
    registry::Lab,
    wire::{Accepted, Answer, Grant, Offer, Record, Signed, output},
    worker::Worker,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    offer: Signed<Offer>,
    grant: Signed<Grant>,
    answer: Signed<Answer>,
}

pub struct Outbox {
    db: Connection,
}

impl Outbox {
    pub fn open(file: &std::path::Path) -> Self {
        let db = Connection::open(file).unwrap();
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS results(
           lease TEXT PRIMARY KEY, body BLOB NOT NULL, acknowledged BLOB) STRICT;",
        )
        .unwrap();
        Self { db }
    }
    pub fn queued(&self) -> u32 {
        self.db
            .query_row(
                "SELECT COUNT(*) FROM results WHERE acknowledged IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }
    pub fn run(&self, w: &Worker, lab: &Lab, grant: &Signed<Grant>, at: Time) -> Option<()> {
        let job = w.claim(lab, grant, at)?;
        let g = &grant.body;
        let offer = lab.snapshot().offers.get(&g.offer)?.proof.clone();
        let answer = Answer {
            grant: g.reference(),
            output: output(&job, g.shard),
        }
        .sign(&w.execution);
        let body = serde_json::to_vec(&Row {
            offer,
            grant: grant.clone(),
            answer,
        })
        .ok()?;
        self.db
            .execute(
                "INSERT INTO results(lease,body) VALUES(?1,?2)",
                params![g.lease, body],
            )
            .ok()?;
        Some(())
    }
    fn pending(&self, w: &Worker, lease: &str) -> Option<Row> {
        let bytes: Vec<u8> = self
            .db
            .query_row(
                "SELECT body FROM results WHERE lease=?1 AND acknowledged IS NULL",
                [lease],
                |r| r.get(0),
            )
            .ok()?;
        let row: Row = serde_json::from_slice(&bytes).ok()?;
        let o = &row.offer.body;
        let g = &row.grant.body;
        let key = w.execution.public_key();
        let pair = &w.witness.pairing;
        if !w.witness.authentic()
            || o.authority != w.witness.pin
            || o.execution != key
            || o.fingerprint != pair.fingerprint()
            || o.target != pair.target
            || !row.offer.verify(&key)
            || !row.grant.verify(&w.witness.pin.controller)
            || g.offer != o.reference()
            || g.lease != lease
            || row.answer.body.grant != g.reference()
            || !row.answer.verify(&key)
        {
            return None;
        }
        Some(row)
    }
    pub fn send(&self, w: &Worker, lab: &Lab, lease: &str, at: Time) -> Option<Signed<Accepted>> {
        let row = self.pending(w, lease)?;
        let bytes = serde_json::to_vec(&row.answer).ok()?;
        lab.receive(&row.grant, &bytes, at, |p| w.execution.sign(p))
    }
    pub fn confirm(&self, w: &Worker, lease: &str, acceptance: &Signed<Accepted>) -> bool {
        let Some(row) = self.pending(w, lease) else {
            return false;
        };
        let g = &row.grant.body;
        let ack = &acceptance.body;
        if !acceptance.verify(&w.witness.pin.controller)
            || ack.grant != g.reference()
            || ack.result != row.answer.body.reference()
            || !(g.issued..g.expires).contains(&ack.at)
        {
            return false;
        }
        let proof = serde_json::to_vec(acceptance).unwrap();
        self.db
            .execute(
                "UPDATE results SET acknowledged=?1 WHERE lease=?2 AND acknowledged IS NULL",
                params![proof, lease],
            )
            .unwrap()
            == 1
    }
}

#[test]
fn a_restart_permits_only_delivery_of_an_already_claimed_unexpired_result() {
    use super::{allocation::Request, journal::time, registry::START, reservation::Token};
    for who in ["restart", "partition", "clock"] {
        let mut lab = Lab::new();
        let mut w = Worker::enroll(&lab, 1, 1, 1, START);
        let t = time(0);
        let offer = lab.consent(&mut w, 1, 1, t);
        let job = lab.order(1, &[&offer], t);
        lab.submit(&job, t).unwrap();
        let slot = Token::new(1, &offer, 1, t, time(10));
        assert!(lab.reserve(&slot, t));
        let grant = lab.allocate(&Request::new(&slot, &job, 1), t).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let spool = Outbox::open(&dir.path().join("worker.db"));
        spool.run(&w, &lab, &grant, t).unwrap();
        match who {
            "restart" => lab.restart(t),
            "partition" => lab.interrupt(t),
            _ => assert!(lab.step(time(-1), "bad clock", |_, _| Some(())).is_none()),
        }
        assert!(spool.send(&w, &lab, &slot.lease, t).is_none());
        assert!(lab.reconcile(time(1)));
        assert!(spool.run(&w, &lab, &grant, time(1)).is_none());
        let reply = spool.send(&w, &lab, &slot.lease, time(9));
        if who == "clock" {
            assert!(reply.is_none());
        } else {
            assert!(spool.confirm(&w, &slot.lease, &reply.unwrap()));
        }
        assert_eq!(lab.snapshot().claims.len(), 1);
    }
}

#[test]
fn a_lost_reply_can_only_recover_the_original_acknowledgement() {
    use super::{allocation::Request, journal::time, registry::START, reservation::Token};
    let mut home = Lab::new();
    let mut worker = Worker::enroll(&home, 1, 1, 1, START);
    let other = Worker::enroll(&home, 2, 1, 2, START);
    let t = time(0);
    let offer = home.consent(&mut worker, 1, 1, t);
    let order = home.order(1, &[&offer], t);
    home.submit(&order, t).unwrap();
    let token = Token::new(1, &offer, 1, t, time(30));
    assert!(home.reserve(&token, t));
    let grant = home.allocate(&Request::new(&token, &order, 0), t).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pending.db");
    let spool = Outbox::open(&path);
    spool.run(&worker, &home, &grant, t).unwrap();
    let first = spool.send(&worker, &home, &token.lease, t).unwrap();
    drop(spool);
    home.restart(t);
    let spool = Outbox::open(&path);
    assert!(spool.send(&worker, &home, &token.lease, t).is_none());
    assert!(home.reconcile(time(31)));
    assert!(spool.run(&worker, &home, &grant, time(31)).is_none());
    assert!(spool.send(&other, &home, &token.lease, time(31)).is_none());
    let mut wrong = first.body.clone();
    wrong.result = "a".repeat(64);
    let invalid = wrong.sign(home.broker.control_key.as_ref().unwrap());
    assert!(!spool.confirm(&worker, &token.lease, &invalid));
    assert_eq!(spool.queued(), 1);
    let recovered = spool.send(&worker, &home, &token.lease, time(31)).unwrap();
    assert_eq!(recovered, first);
    assert!(spool.confirm(&worker, &token.lease, &recovered));
    assert_eq!(spool.queued(), 0);
    let saved = home.snapshot();
    assert_eq!((saved.results.len(), saved.claims.len()), (1, 1));
}
