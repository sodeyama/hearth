use super::*;

pub(super) fn assigned() -> (Signed<Order>, Vec<Signed<Offer>>, Signed<Grant>) {
    let offers = vec![offer(0).sign(&key(3)).unwrap()];
    let order = order(&offers).sign(&key(2)).unwrap();
    let grant = Grant {
        order: order.body.reference(),
        offer: offers[0].body.reference(),
        lease: token(17),
        shard: 0,
        attempt: 1,
        task: task::writer().digest().unwrap(),
        reservation: hash(18),
        issued: START + 100,
        expires: START + 300_000,
    }
    .sign(&key(1))
    .unwrap();
    (order, offers, grant)
}

pub(super) fn permits(grant: &Signed<Grant>) -> Vec<Signed<Permit>> {
    let reference = grant.body.reference();
    let first = Permit {
        grant: reference.clone(),
        sequence: 1,
        predecessor: reference.clone(),
        issued: START + 100,
        expires: START + 60_100,
    }
    .sign(&key(1))
    .unwrap();
    let next = Permit {
        grant: reference,
        sequence: 2,
        predecessor: first.body.reference(),
        issued: START + 30_100,
        expires: START + 90_100,
    }
    .sign(&key(1))
    .unwrap();
    vec![first, next]
}

#[test]
fn a_grant_selects_a_specific_offer_from_the_approved_set() {
    let (order, offers, grant) = assigned();
    let v: Value = serde_json::from_str(include_str!("grant.json")).unwrap();
    check(&v, "grant", &grant, 1);
    let task = task::writer();
    let matches = |g: &Signed<Grant>| g.linked_offer(&owner(), &order, &offers, &task).is_some();
    assert!(matches(&grant));
    assert!(!matches(&grant.body.clone().sign(&key(2)).unwrap()));
    assert!(!matches(&grant.body.clone().sign(&key(3)).unwrap()));
    for bad in [
        Grant {
            order: hash(31),
            ..grant.body.clone()
        },
        Grant {
            offer: offer(1).reference(),
            ..grant.body.clone()
        },
        Grant {
            shard: 1,
            ..grant.body.clone()
        },
        Grant {
            attempt: 0,
            ..grant.body.clone()
        },
        Grant {
            issued: order.body.issued - 1,
            ..grant.body.clone()
        },
        Grant {
            expires: order.body.expires + 1,
            ..grant.body.clone()
        },
        Grant {
            reservation: token(1),
            ..grant.body.clone()
        },
    ] {
        assert!(!matches(&bad.sign(&key(1)).unwrap()))
    }
    let other = Task {
        slot: token(60),
        ..task.clone()
    };
    assert!(
        grant
            .linked_offer(&owner(), &order, &offers, &other)
            .is_none()
    );
}

#[test]
fn no_renewal_gaps_or_old_signatures() {
    let (_, _, grant) = assigned();
    let v: Value = serde_json::from_str(include_str!("grant.json")).unwrap();
    let chain = permits(&grant);
    check(&v, "permit", &chain[0], 1);
    check(&v, "successor", &chain[1], 1);
    let live = |links: &[Signed<Permit>]| grant.permits(&key(1).public_key(), links);
    assert!(live(&chain));
    assert!(live(&chain[..1]));
    assert!(!live(&chain[..0]));
    assert!(!live(&chain[1..]));
    assert!(!live(&[chain[0].clone(), chain[0].clone()]));
    assert!(!live(&[
        chain[0].clone(),
        chain[1].body.clone().sign(&key(3)).unwrap()
    ]));
    let next = &chain[1].body;
    for denied in [
        Permit {
            sequence: 3,
            ..next.clone()
        },
        Permit {
            issued: chain[0].body.expires,
            ..next.clone()
        },
        Permit {
            predecessor: grant.body.reference(),
            ..next.clone()
        },
        Permit {
            expires: next.expires + 1,
            ..next.clone()
        },
        Permit {
            issued: chain[0].body.issued,
            ..next.clone()
        },
        Permit {
            grant: hash(10),
            ..next.clone()
        },
    ] {
        assert!(!live(&[chain[0].clone(), denied.sign(&key(1)).unwrap()]));
    }
}
