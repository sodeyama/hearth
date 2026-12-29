use super::*;

pub(super) fn proof(
    run: &OwnerRun<'_>,
    result: &CheckedResult,
) -> (WritingProof, Signed<Accepted>) {
    let a = run.reply.award.as_ref().unwrap();
    let g = &a.grant.body;
    let o = &run.plan.offers[0].body;
    let c = result.commitment();
    let mut prev = g.reference();
    let kinds = [Kind::Claim, Kind::Started, Kind::Finished, Kind::Released];
    let events = std::array::from_fn(|i| {
        let e = Event {
            grant: g.reference(),
            sequence: i as u32 + 1,
            previous: prev.clone(),
            permit: a.permit.body.reference(),
            kind: kinds[i],
            stop: String::new(),
            local_barrier: o.local_barrier,
            stop_revision: o.stop_revision,
            result: if i < 2 {
                String::new()
            } else {
                c.digest().into()
            },
            observed: g.issued + 10 * i as i64,
        };
        prev = e.reference();
        e.sign(&key(3)).unwrap()
    });
    let handback = Handback {
        grant: g.reference(),
        reservation: g.reservation.clone(),
        unit: hash(111),
        ending: Ending::Finished,
        result: c.digest().into(),
        exit: hash(112),
        confirmation: hash(113),
        observed: g.issued + 25,
    }
    .sign(&key(21))
    .unwrap();
    let delivery = Delivery {
        grant: g.reference(),
        event: prev,
        permit: a.permit.body.reference(),
        role: Role::Generate,
        result: c.digest().into(),
        bytes: c.bytes(),
        issued: g.issued + 40,
    }
    .sign(&key(3))
    .unwrap();
    let proof = WritingProof {
        events,
        delivery,
        handback,
    };
    let accepted = Accepted {
        grant: g.reference(),
        permit: a.permit.body.reference(),
        delivery: proof.reference(),
        accepted: g.issued + 50,
    }
    .sign(&key(1))
    .unwrap();
    (proof, accepted)
}

#[test]
fn neither_the_execution_signature_nor_a_controller_receipt_can_replace_physical_evidence() {
    let (policy, plan, request, d) = plan::setup();
    let run = OwnerRun {
        plan: &plan,
        policy: &policy,
        request: &request,
        reply: &d,
    };
    let award = d.award.as_ref().unwrap();
    let checked = plan
        .verified()
        .unwrap()
        .check_writing(&award.task, &results::output(4), &[])
        .unwrap();
    let (p, ack) = proof(&run, &checked);
    let ok = |proof: &WritingProof| run.acknowledged(proof, &checked, &ack);
    assert!(ok(&p));
    let mut staged = results::output(4);
    assert!(run.recorded(&p, &staged, None));
    assert!(run.recorded(&p, &staged, Some(&ack)));
    staged.bytes.pop();
    assert!(!run.recorded(&p, &staged, None));
    assert!(!run.recorded(&p, &staged, Some(&ack)));
    let mut staged = results::output(4);
    staged.metrics.insert("pass_rate".to_string(), 1.0);
    assert!(!run.recorded(&p, &staged, Some(&ack)));
    let mut second = p.clone();
    second.handback.body.observed += 1;
    second.handback = second.handback.body.sign(&key(21)).unwrap();
    assert!(run.checked(&second, &checked, ack.body.accepted));
    assert!(!ok(&second));
    let mut receipt = ack.body.clone();
    receipt.delivery = second.reference();
    assert!(run.acknowledged(&second, &checked, &receipt.sign(&key(1)).unwrap()));
    let mut bare = ack.body.clone();
    bare.delivery = p.delivery.body.reference();
    assert!(!run.acknowledged(&p, &checked, &bare.sign(&key(1)).unwrap()));
    assert!(!run.checked(&p, &checked, award.permit.body.expires));
    let mut altered = p.clone();
    altered.handback = altered.handback.body.sign(&key(3)).unwrap();
    assert!(!ok(&altered));
    for h in [
        Handback {
            result: hash(116),
            ..p.handback.body.clone()
        },
        Handback {
            observed: award.grant.body.issued + 19,
            ..p.handback.body.clone()
        },
        Handback {
            observed: award.grant.body.issued + 31,
            ..p.handback.body.clone()
        },
        Handback {
            ending: Ending::Interrupted,
            result: String::new(),
            ..p.handback.body.clone()
        },
    ] {
        let candidate = WritingProof {
            handback: h.sign(&key(21)).unwrap(),
            ..p.clone()
        };
        assert!(!ok(&candidate));
    }
    altered = p.clone();
    altered.events.swap(1, 2);
    assert!(!ok(&altered));
    let mut wrong = ack.clone();
    wrong.body.delivery = hash(115);
    wrong = wrong.body.sign(&key(1)).unwrap();
    assert!(!run.acknowledged(&p, &checked, &wrong));
}
