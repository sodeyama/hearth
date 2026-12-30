use super::*;

#[test]
fn preparation_and_home_commitment_bind_amount_time_and_both_decisions() {
    let (file, s, _) = selection::selected();
    let job = file.verify(file.requester(), 98100).unwrap();
    let charge = Charge::shard(&job, s.choice.body.shard).unwrap();
    let w = &s.route.willing.body;
    let issue = |issuer, n| {
        Terms {
            route: s.route.reference(),
            issuer,
            max_open: 2,
            exposure_ncu: 5.0,
            issued: 122000,
            expires: 138500,
        }
        .sign(&key(n))
        .unwrap()
    };
    let limits = Limits {
        home: issue(w.requester.guild.clone(), 10),
        provider: Some(issue(w.writer.guild.clone(), 20)),
    };
    let quote = |price, t| Pledge::quote(&s, &limits, price, t);
    assert!(quote(charge, 121999).is_none());
    assert!(quote(charge, 138500).is_none());
    assert!(
        quote(
            Charge {
                scores_ncu: 0.0,
                ..charge
            },
            125000
        )
        .is_none()
    );
    let pledge = quote(charge, 125000).unwrap().sign(&key(20)).unwrap();
    let commitment = Commitment {
        pledge: pledge.body.reference(),
        issued: 126000,
    }
    .sign(&key(10))
    .unwrap();
    let committed = Committed {
        preparation: Preparation { limits, pledge },
        commitment,
    };
    let at = |c: &Committed, t| c.matches_choice(&s, charge, t);
    assert!(!at(&committed, 125999));
    assert!(at(&committed, 126000));
    assert!(at(&committed, 138499));
    assert!(!at(&committed, 138500));
    assert!(!committed.matches_choice(
        &s,
        Charge {
            writer_ncu: charge.writer_ncu.next_up(),
            ..charge
        },
        127000
    ));
    let mut wrong = committed.clone();
    let t = &mut wrong.preparation.limits.home;
    t.body.exposure_ncu = 10.0;
    *t = t.body.clone().sign(&key(10)).unwrap();
    assert!(!at(&wrong, 128000));
    let mut wrong = committed.clone();
    wrong.commitment = wrong.commitment.body.sign(&key(20)).unwrap();
    assert!(!at(&wrong, 128000));
    let mut wrong = committed.clone();
    wrong.preparation.pledge = wrong.preparation.pledge.body.sign(&key(10)).unwrap();
    assert!(!at(&wrong, 128000));
    let mut wrong = committed.clone();
    wrong.commitment.body.issued = 124999;
    wrong.commitment = wrong.commitment.body.sign(&key(10)).unwrap();
    assert!(!at(&wrong, 128000));
    let doc = serde_json::to_vec(&committed).unwrap();
    let recovered: Committed = crate::document::decode(&doc).unwrap();
    assert!(at(&recovered, 128000));
    assert!(crate::document::decode::<Signed<Commitment>>(&doc).is_err());
}
