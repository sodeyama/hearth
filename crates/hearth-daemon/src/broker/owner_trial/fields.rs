use super::{
    allocation::Request,
    journal::time,
    outbox::Outbox,
    registry::{Lab, START},
    reservation::Token,
    wire::{Record, Signed},
    worker::Worker,
};
use serde_json::{Value, json};

fn variations(doc: &Value) -> Vec<Value> {
    let mut changes = Vec::new();
    match doc {
        Value::Object(map) => {
            for (name, field) in map {
                for new in variations(field) {
                    let mut changed = doc.clone();
                    changed[name] = new;
                    changes.push(changed)
                }
            }
        }
        Value::Array(items) => {
            for (index, field) in items.iter().enumerate() {
                for new in variations(field) {
                    let mut changed = doc.clone();
                    changed[index] = new;
                    changes.push(changed)
                }
            }
        }
        Value::String(s) => {
            let mut value = s.clone();
            value.replace_range(..1, if s.starts_with('a') { "b" } else { "a" });
            changes.push(value.into())
        }
        Value::Number(n) => changes.push(json!(n.as_i64().unwrap() + 1)),
        _ => panic!("unexpected trial field"),
    }
    changes
}

fn check<T: Record>(proof: &Signed<T>, signer: &str) {
    let doc = serde_json::to_value(proof).unwrap();
    assert!(Signed::<T>::parse(&serde_json::to_vec(&doc).unwrap(), signer).is_some());
    for changed in variations(&doc) {
        let bytes = serde_json::to_vec(&changed).unwrap();
        assert!(Signed::<T>::parse(&bytes, signer).is_none());
    }
}

#[test]
fn all_record_fields_and_immutable_links_are_checked() {
    let home = Lab::new();
    let mut a = Worker::enroll(&home, 1, 1, 1, START);
    let mut b = Worker::enroll(&home, 2, 1, 2, START);
    let now = time(0);
    let first = home.consent(&mut a, 1, 1, now);
    let second = home.consent(&mut b, 2, 2, now);
    let job = home.order(9, &[&first, &second], now);
    home.submit(&job, now).unwrap();
    let token = Token::new(1, &first, 1, now, time(50));
    assert!(home.reserve(&token, now));
    let grant = home.allocate(&Request::new(&token, &job, 0), now).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let queue = Outbox::open(&dir.path().join("outbox.db"));
    queue.run(&a, &home, &grant, now).unwrap();
    let reply = queue.send(&a, &home, &token.lease, now).unwrap();
    let mut journal = home.snapshot();
    let delivered = &journal.results[&token.lease].proof;
    check(&first, &a.execution.public_key());
    check(&job, &home.pin.member);
    check(&grant, &home.pin.controller);
    check(delivered, &a.execution.public_key());
    check(&reply, &home.pin.controller);
    assert!(journal.inspect(&home.pin, &job.body.job).is_some());
    journal.claims.get_mut(&token.lease).unwrap().instance = b.instance;
    assert!(journal.inspect(&home.pin, &job.body.job).is_none());
    let mut journal = home.snapshot();
    journal
        .offers
        .get_mut(&token.offer)
        .unwrap()
        .witness
        .approval
        .clear();
    assert!(journal.inspect(&home.pin, &job.body.job).is_none());
    let mut journal = home.snapshot();
    journal
        .reservations
        .get_mut(&token.id)
        .unwrap()
        .token
        .target = second.body.target;
    assert!(journal.inspect(&home.pin, &job.body.job).is_none());
}
