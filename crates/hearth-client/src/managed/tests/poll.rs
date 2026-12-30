use super::*;

pub(super) fn request() -> Request {
    let host = barrier::bound().host;
    let offer = offer(0).reference();
    let hold = PoolHold {
        host: host.clone(),
        offer: offer.clone(),
        reservation: hash(18),
        epoch: 7,
        memory_gib: 4,
        issued: START + 12,
        expires: START + 300_000,
    }
    .sign(&key(21))
    .unwrap();
    let poll = Poll {
        home: owner().guild,
        target: host.device.target,
        offer,
        hold: hold.body.reference(),
        id: token(77),
        issued: START + 20,
    }
    .sign(&key(3))
    .unwrap();
    Request { poll, hold }
}

#[test]
fn empty_and_negative_answers_are_signed_for_the_exact_request() {
    let v: Value = serde_json::from_str(include_str!("poll.json")).unwrap();
    let r = request();
    let pin = &r.hold.body.host;
    check(&v, "hold", &r.hold, 21);
    check(&v, "poll", &r.poll, 3);
    assert!(r.current(pin, START + 20));
    assert!(!r.current(pin, START + 19));
    assert!(!r.current(pin, START + 60_021));
    assert!(r.current(pin, START + 60_020));
    assert!(!r.current(pin, START + 300_000));
    let (_, _, grant) = grant::assigned();
    let permits = grant::permits(&grant);
    let work = Some((&grant, &permits[0]));
    for (name, outcome) in [
        ("waiting", Outcome::Waiting),
        ("refused", Outcome::Refused),
        ("allocation", Outcome::Granted),
    ] {
        let mut a = Allocation {
            poll: r.poll.body.reference(),
            outcome,
            grant: String::new(),
            permit: String::new(),
            decided: START + 100,
        };
        let matched = outcome == Outcome::Granted;
        if matched {
            a.grant = grant.body.reference();
            a.permit = permits[0].body.reference();
        }
        let doc = a.sign(&key(1)).unwrap();
        check(&v, name, &doc, 1);
        assert_eq!(doc.answers(pin, &r, work), matched);
        assert_ne!(doc.answers(pin, &r, None), matched);
        let exact = if matched { work } else { None };
        for n in [2, 3, 21] {
            assert!(
                !doc.body
                    .clone()
                    .sign(&key(n))
                    .unwrap()
                    .answers(pin, &r, exact)
            );
        }
        let mut copy = r.clone();
        copy.poll.body.id = token(32);
        copy.poll = copy.poll.body.sign(&key(3)).unwrap();
        assert!(copy.authentic(pin));
        assert!(!doc.answers(pin, &copy, exact));
        assert!(!doc.answers(pin, &r, Some((&grant, &permits[1]))));
    }
}
#[test]
fn only_a_matching_ticket_and_enrolled_execution_key_can_poll() {
    let r = request();
    let pin = &r.hold.body.host;
    for n in [1, 2, 21, 31] {
        let mut other = r.clone();
        other.poll = other.poll.body.sign(&key(n)).unwrap();
        assert!(!other.authentic(pin));
    }
    let mut other = r.clone();
    other.hold.body.epoch += 1;
    other.hold = other.hold.body.sign(&key(21)).unwrap();
    assert!(!other.authentic(pin));
    other.poll.body.hold = other.hold.body.reference();
    other.poll = other.poll.body.sign(&key(3)).unwrap();
    assert!(other.authentic(pin));
    let mut changed = pin.clone();
    changed.instance = token(33);
    assert!(!other.authentic(&changed));
    other.hold = other.hold.body.sign(&key(3)).unwrap();
    assert!(!other.authentic(pin));
}
