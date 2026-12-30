use super::*;

#[test]
fn only_a_signed_contiguous_start_can_follow_the_exact_private_assignment() {
    let (policy, plan, request, reply) = plan::setup();
    let run = OwnerRun {
        plan: &plan,
        policy: &policy,
        request: &request,
        reply: &reply,
    };
    let a = reply.award.as_ref().unwrap();
    let checked = plan
        .verified()
        .unwrap()
        .check_writing(&a.task, &results::output(4), &[])
        .unwrap();
    let (proof, _) = writing::proof(&run, &checked);
    let good = proof.start();
    let at = good.started.body.observed;
    assert!(good.verifies(&run, at));
    assert!(!good.verifies(&run, at - 1));
    let ok = |value: &StartReport| value.verifies(&run, a.permit.body.expires + 1);
    assert!(ok(&good));
    for i in 0..2 {
        for change in 0..10 {
            let mut edited = good.clone();
            let record = if i == 0 {
                &mut edited.claim
            } else {
                &mut edited.started
            };
            let e = &mut record.body;
            match change {
                0 => e.grant = hash(34),
                1 => e.permit = hash(35),
                2 => e.previous = hash(36),
                3 => e.observed = a.permit.body.expires,
                4 => e.observed = a.permit.body.issued - 1,
                5 => e.local_barrier += 1,
                6 => e.stop_revision += 1,
                7 => e.kind = Kind::Renewed,
                8 => e.sequence += 1,
                _ => {}
            }
            *record = e
                .clone()
                .sign(&key(if change == 9 { 21 } else { 3 }))
                .unwrap();
            if i == 0 {
                edited.started.body.previous = edited.claim.body.reference();
                edited.started = edited.started.body.sign(&key(3)).unwrap();
            }
            assert!(!ok(&edited));
        }
    }
}
