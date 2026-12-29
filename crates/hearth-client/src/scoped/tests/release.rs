use super::*;
use crate::managed::{Ending, Handback, Surrender};

#[test]
fn a_dry_hold_needs_both_proofs_even_if_the_operator_decision_has_expired() {
    let (file, s, doc) = selection::selected();
    let job = file.verify(file.requester(), 98100).unwrap();
    let p = machine::provision(&s.route, &job);
    let pin = &p.machine.body.host;
    assert!(p.eligible(&job, &s.route, pin, Some(&doc), s.bid.body.issued));
    let reference = s.bid.body.reference();
    let h = Handback {
        grant: reference.clone(),
        reservation: p.request.hold.body.reservation.clone(),
        unit: String::new(),
        ending: Ending::NoStart,
        result: String::new(),
        exit: "ca".repeat(32),
        confirmation: "bb".repeat(32),
        observed: 201000,
    };
    let proof = |h: Handback, k: u8| {
        let surrender = Surrender {
            grant: reference.clone(),
            handback: h.reference(),
            issued: 202000,
        }
        .sign(&key(k))
        .unwrap();
        NoStart {
            handback: h.sign(&key(8)).unwrap(),
            surrender,
        }
    };
    let link = BidBinding {
        terms: None,
        bid: reference.clone(),
        poll: p.request.poll.body.reference(),
    }
    .sign(&key(20))
    .unwrap();
    let accepts = |v: &NoStart| v.confirms(pin, &p, &s.bid, &link, Some(&s.choice), 205000);
    let invalid = BidBinding {
        terms: None,
        bid: reference.clone(),
        poll: "aa".repeat(32),
    }
    .sign(&key(20))
    .unwrap();
    assert!(!proof(h.clone(), 7).confirms(pin, &p, &s.bid, &invalid, Some(&s.choice), 205000));
    assert!(accepts(&proof(h.clone(), 7)));
    let legacy = serde_json::to_string(&link).unwrap();
    assert!(!legacy.contains("terms"));
    let copy: Signed<BidBinding> = serde_json::from_str(&legacy).unwrap();
    assert!(copy.binds(pin, &p, &s.bid));
    for other in [String::new(), "a6".repeat(32)] {
        let mut bound = link.clone();
        bound.body.terms = Some(("52".repeat(32), other));
        assert!(!bound.binds(pin, &p, &s.bid));
        bound = bound.body.sign(&key(20)).unwrap();
        assert!(bound.binds(pin, &p, &s.bid));
        assert!(proof(h.clone(), 7).confirms(pin, &p, &s.bid, &bound, Some(&s.choice), 205000));
        let mut downgraded = bound.clone();
        downgraded.body.terms = None;
        assert!(!downgraded.binds(pin, &p, &s.bid));
        bound.body.terms.as_mut().unwrap().0 = "55".repeat(32);
        assert!(!bound.binds(pin, &p, &s.bid));
        bound.body.terms.as_mut().unwrap().1 = "bad".into();
        let malformed = bound.body.sign(&key(20)).unwrap();
        assert!(!malformed.binds(pin, &p, &s.bid));
    }
    assert!(!accepts(&proof(h.clone(), 8)));
    for altered in [
        Handback {
            ending: Ending::Interrupted,
            unit: "72".repeat(32),
            ..h.clone()
        },
        Handback {
            observed: 120500,
            ..h.clone()
        },
        Handback {
            reservation: "bf".repeat(32),
            ..h.clone()
        },
        Handback {
            grant: s.choice.body.reference(),
            ..h
        },
    ] {
        assert!(!accepts(&proof(altered, 7)));
    }
    let r = Release {
        bid: reference,
        choice: s.choice.body.reference(),
        issued: 203000,
    };
    let ok = |x: &Signed<Release>| x.ends_bid(&pin.owner.guild, &s.bid, Some(&s.choice), 204000);
    assert!(ok(&r.clone().sign(&key(20)).unwrap()));
    assert!(!ok(&r.clone().sign(&key(10)).unwrap()));
    let empty = Release {
        choice: String::new(),
        ..r
    }
    .sign(&key(20))
    .unwrap();
    assert!(!ok(&empty));
    assert!(empty.ends_bid(&pin.owner.guild, &s.bid, None, 205000));
}
