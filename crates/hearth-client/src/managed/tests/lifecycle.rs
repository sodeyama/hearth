use super::*;

pub(super) fn records(
    grant: &Signed<Grant>,
    permits: &[Signed<Permit>],
) -> (Vec<Signed<Event>>, Signed<Delivery>, Signed<Accepted>) {
    let reference = grant.body.reference();
    let mut previous = reference.clone();
    let mut events = Vec::new();
    let result = task::output();
    for (i, (kind, time)) in [
        (Kind::Claim, 150),
        (Kind::Started, 151),
        (Kind::Renewed, 30_200),
        (Kind::Finished, 40_000),
        (Kind::Released, 40_001),
    ]
    .into_iter()
    .enumerate()
    {
        let event = Event {
            grant: reference.clone(),
            sequence: (i + 1) as u32,
            previous,
            permit: permits[usize::from(i >= 2)].body.reference(),
            kind,
            stop: String::new(),
            local_barrier: 1,
            stop_revision: 2,
            result: if i >= 3 {
                result.digest().to_owned()
            } else {
                String::new()
            },
            observed: START + time,
        }
        .sign(&key(3))
        .unwrap();
        previous = event.body.reference();
        events.push(event);
    }
    let permit = permits[1].body.reference();
    let delivery = Delivery {
        grant: reference.clone(),
        event: previous,
        permit: permit.clone(),
        role: Role::Generate,
        result: result.digest().to_owned(),
        bytes: result.bytes(),
        issued: START + 40_002,
    }
    .sign(&key(3))
    .unwrap();
    let accepted = Accepted {
        grant: reference,
        permit,
        delivery: delivery.body.reference(),
        accepted: START + 40_003,
    }
    .sign(&key(1))
    .unwrap();
    (events, delivery, accepted)
}

#[test]
fn execution_and_acceptance_vectors_use_separate_keys() {
    let (_, _, grant) = grant::assigned();
    let permits = grant::permits(&grant);
    let (events, delivery, accepted) = records(&grant, &permits);
    let v: Value = serde_json::from_str(include_str!("lifecycle.json")).unwrap();
    for (doc, name) in events
        .iter()
        .zip(["claim", "started", "renewed", "finished", "released"])
    {
        check(&v, name, doc, 3);
        assert!(!doc.authentic(&key(1).public_key()));
    }
    check(&v, "delivery", &delivery, 3);
    check(&v, "accepted", &accepted, 1);
    assert!(!accepted.authentic(&key(3).public_key()));
    assert!(!delivery.authentic(&key(1).public_key()));
}

#[test]
fn only_stop_events_have_stop_ids_and_only_completed_events_have_results() {
    let (_, _, grant) = grant::assigned();
    let (events, _, _) = records(&grant, &grant::permits(&grant));
    let mut e = events[1].body.clone();
    for kind in [Kind::Intake, Kind::Finish, Kind::Emergency] {
        e.kind = kind;
        e.stop.clear();
        assert!(!e.valid());
        e.stop = token(9);
        assert!(e.valid());
        e.result = hash(25);
        assert!(!e.valid());
        e.result.clear();
    }
    for kind in [
        Kind::Claim,
        Kind::Started,
        Kind::Renewed,
        Kind::Interrupted,
        Kind::NoStart,
        Kind::Finished,
        Kind::Released,
    ] {
        e.kind = kind;
        e.stop = token(9);
        assert!(!e.valid());
        e.stop.clear();
        let complete = matches!(kind, Kind::Finished | Kind::Released);
        assert_ne!(e.valid(), complete);
        e.result = hash(25);
        assert_eq!(e.valid(), complete);
        e.result.clear();
    }
}
