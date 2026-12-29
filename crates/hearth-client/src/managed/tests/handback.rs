use super::*;

fn proof(grant: &Signed<Grant>, ending: Ending) -> Handback {
    Handback {
        grant: grant.body.reference(),
        reservation: grant.body.reservation.clone(),
        unit: if ending == Ending::NoStart {
            String::new()
        } else {
            hash(81)
        },
        ending,
        result: if ending == Ending::Finished {
            task::output().digest().into()
        } else {
            String::new()
        },
        exit: hash(82),
        confirmation: hash(83),
        observed: START + 40_001,
    }
}

#[test]
fn handback_and_surrender_have_independent_wire_examples() {
    let v: Value = serde_json::from_str(include_str!("handback.json")).unwrap();
    let (_, _, g) = grant::assigned();
    let h = proof(&g, Ending::Finished).sign(&key(21)).unwrap();
    check(&v, "return", &h, 21);
    let n = proof(&g, Ending::NoStart).sign(&key(21)).unwrap();
    check(&v, "no_start", &n, 21);
    let s = Surrender {
        grant: g.body.reference(),
        handback: n.body.reference(),
        issued: START + 40_002,
    }
    .sign(&key(3))
    .unwrap();
    check(&v, "surrender", &s, 3);
}

#[test]
fn a_handoff_cannot_replace_a_surrender_or_name_another_grant() {
    let (p, _, r, d) = plan::setup();
    let pin = &p.host;
    let grant = &d.award.as_ref().unwrap().grant;
    let when = START + 40_002;
    for end in [Ending::Finished, Ending::NoStart, Ending::Interrupted] {
        let h = proof(grant, end);
        let signed = h.clone().sign(&key(21)).unwrap();
        let ok = |s: &Signed<Handback>| s.returned(pin, &r, &d, when);
        assert!(ok(&signed));
        assert!(!signed.returned(pin, &r, &d, h.observed - 1));
        for n in [1, 2, 3] {
            assert!(!ok(&h.clone().sign(&key(n)).unwrap()));
        }
        for other in [
            Handback {
                grant: hash(111),
                ..h.clone()
            },
            Handback {
                reservation: hash(111),
                ..h.clone()
            },
            Handback {
                confirmation: hash(0),
                ..h.clone()
            },
            Handback {
                exit: hash(0),
                ..h.clone()
            },
            Handback {
                unit: hash(0),
                ..h.clone()
            },
            Handback {
                observed: grant.body.issued - 1,
                ..h.clone()
            },
            Handback {
                result: if h.result.is_empty() {
                    hash(1)
                } else {
                    String::new()
                },
                ..h.clone()
            },
        ] {
            assert!(!ok(&other.sign(&key(21)).unwrap()));
        }
        let s = Surrender {
            grant: h.grant.clone(),
            handback: h.reference(),
            issued: when,
        };
        for n in [1, 2, 3, 21] {
            let doc = s.clone().sign(&key(n)).unwrap();
            assert_eq!(doc.gives_up(pin, &r, &d, &signed, when), n == 3);
        }
        let early = Surrender {
            issued: h.observed - 1,
            ..s.clone()
        }
        .sign(&key(3))
        .unwrap();
        assert!(!early.gives_up(pin, &r, &d, &signed, when));
        let later = s.sign(&key(3)).unwrap();
        let changed = Handback {
            unit: hash(83),
            ..h
        }
        .sign(&key(21))
        .unwrap();
        assert!(!later.gives_up(pin, &r, &d, &changed, when));
    }
}
