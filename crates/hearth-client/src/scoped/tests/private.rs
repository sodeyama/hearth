use super::*;
use crate::managed::{Delivery, Ending, Event, Grant, Handback, Kind, Permit, Role, WritingProof};

fn registered(route: &Route) -> RegisteredExecution {
    use crate::managed::{Binding, Enrollment, Registration};
    let host = machine::host(route);
    let pairing = machine::pairing(route);
    let device = crate::device::Device {
        target: pairing.target.clone(),
        fingerprint: pairing.fingerprint(),
        registered_at: 104,
        revoked_at: None,
        last_seen: Some(110),
        stop_revision: 3,
        closed_through: 3,
    };
    let binding = Binding {
        host,
        control: pairing.device_key.clone(),
        id: "ec".repeat(16),
        issued: 108000,
        expires: 109000,
    }
    .sign(&key(7))
    .unwrap();
    let approval = Enrollment {
        binding: binding.body.reference(),
        issued: 108010,
    }
    .sign(&key(3))
    .unwrap();
    RegisteredExecution {
        registration: Registration {
            pairing,
            binding,
            approval,
        },
        device,
        enrolled: 108100,
    }
}

#[test]
fn retain_signed_machine_evidence_without_sending_it_to_the_home_operator() {
    let l = rehearsal::Lab::new();
    let r = l.replay();
    let p = machine::provision(&l.s.route, r.job());
    let enrollment = registered(&l.s.route);
    let hosted = &enrollment.registration.binding.body.host;
    let reference = p.machine.body.reference();
    let mut local = LocalState {
        host: hosted,
        active_machine: Some(&reference),
        active_offer: &p.request.hold.body.offer,
        last_seen_ms: 110000,
        begins_ms: 114000,
        ends_ms: 155000,
        revision: 9,
        local_barrier: 4,
        stop_revision: 3,
        reservation: &p.request.hold.body.reservation,
        epoch: 5,
        memory_gib: p.request.hold.body.memory_gib,
    };
    let o = task::output();
    let answer = written::report(&r);
    let w = &answer.writer.body;
    let link = BidBinding {
        terms: None,
        bid: l.s.bid.body.reference(),
        poll: p.request.poll.body.reference(),
    }
    .sign(&key(20))
    .unwrap();
    let grant = Grant {
        order: w.rehearsal.clone(),
        offer: p.request.hold.body.offer.clone(),
        lease: l.s.choice.body.lease.clone(),
        shard: 0,
        attempt: 1,
        task: w.task.clone(),
        reservation: p.request.hold.body.reservation.clone(),
        issued: 125000,
        expires: 136000,
    }
    .sign(&key(20))
    .unwrap();
    let tag = grant.body.reference();
    let permit = Permit {
        grant: tag.clone(),
        sequence: 1,
        predecessor: tag.clone(),
        issued: 125000,
        expires: 136000,
    }
    .sign(&key(20))
    .unwrap();
    let mut prev = tag.clone();
    let events = std::array::from_fn(|i| {
        let e = Event {
            grant: tag.clone(),
            sequence: i as u32 + 1,
            previous: prev.clone(),
            permit: permit.body.reference(),
            kind: [Kind::Claim, Kind::Started, Kind::Finished, Kind::Released][i],
            stop: String::new(),
            local_barrier: 4,
            stop_revision: 3,
            result: if i >= 2 {
                w.result.clone()
            } else {
                String::new()
            },
            observed: 125100 + i as i64 * 100,
        };
        prev = e.reference();
        e.sign(&key(7)).unwrap()
    });
    let handback = Handback {
        grant: tag.clone(),
        reservation: grant.body.reservation.clone(),
        unit: "ab".repeat(32),
        ending: Ending::Finished,
        result: w.result.clone(),
        exit: "cd".repeat(32),
        confirmation: "ef".repeat(32),
        observed: 125350,
    }
    .sign(&key(8))
    .unwrap();
    let delivery = Delivery {
        grant: tag,
        event: prev,
        permit: permit.body.reference(),
        role: Role::Generate,
        result: w.result.clone(),
        bytes: w.bytes,
        issued: 125500,
    }
    .sign(&key(7))
    .unwrap();
    let proof = WritingProof {
        events,
        handback,
        delivery,
    };
    let saved = r
        .record_return(
            &local,
            &WritingEvidence {
                registered: &enrollment,
                provision: &p,
                binding: &link,
                grant: &grant,
                permit: &permit,
                returned: &proof,
            },
            &o,
            &[],
            127000,
        )
        .unwrap();
    let stored = serde_json::to_vec(&saved).unwrap();
    let limits = &l.budget.preparation.limits;
    let mut bound = link.body.clone();
    bound.terms = Some(limits.references());
    let signed = bound.sign(&key(20)).unwrap();
    assert!(signed.binds(hosted, &p, &l.s.bid));
    assert!(l.s.bid.body.issued < limits.home.body.issued);
    assert!(
        r.record_return(
            &local,
            &WritingEvidence {
                registered: &enrollment,
                provision: &p,
                binding: &signed,
                grant: &grant,
                permit: &permit,
                returned: &proof
            },
            &o,
            &[],
            127000
        )
        .is_none()
    );
    let prior = crate::document::decode::<RecordedReturn>(&stored).unwrap();
    let verify = |registered: &RegisteredExecution,
                  live: &LocalState<'_>,
                  g: &Signed<Grant>,
                  returned: &WritingProof| {
        let e = WritingEvidence {
            registered,
            provision: &p,
            binding: &link,
            grant: g,
            permit: &permit,
            returned,
        };
        r.check_private(live, &e, &prior, &o, &[], 127000)
    };
    let check = |state: &LocalState<'_>, g: &Signed<Grant>, proof: &WritingProof| {
        verify(&enrollment, state, g, proof)
    };
    assert_eq!(check(&local, &grant, &proof).as_ref(), Some(w));
    let rejects = |e: &RegisteredExecution| assert!(verify(e, &local, &grant, &proof).is_none());
    let mut changed = enrollment.clone();
    changed.device.target.generation += 1;
    rejects(&changed);
    let mut changed = enrollment.clone();
    changed.registration.approval = changed.registration.approval.body.sign(&key(7)).unwrap();
    rejects(&changed);
    let mut changed = enrollment.clone();
    changed.device.revoked_at = Some(111);
    rejects(&changed);
    let mut changed = enrollment.clone();
    changed.enrolled = 112001;
    rejects(&changed);
    let mut changed = enrollment.clone();
    changed.device.closed_through = 2;
    rejects(&changed);
    let public = serde_json::to_string(&answer).unwrap();
    for field in [
        &hosted.device.execution,
        &hosted.enforcer,
        &hosted.instance,
        &hosted.pool,
        &grant.body.reservation,
        &proof.handback.body.unit,
    ] {
        assert!(!public.contains(field));
    }
    let mut wrong = proof.clone();
    wrong.handback = wrong.handback.body.sign(&key(7)).unwrap();
    assert!(check(&local, &grant, &wrong).is_none());
    for n in 0..4 {
        let mut revised = proof.clone();
        let h = &mut revised.handback.body;
        match n {
            0 => h.observed += 1,
            1 => h.unit = "13".repeat(32),
            2 => h.exit = "14".repeat(32),
            _ => h.confirmation = "15".repeat(32),
        }
        revised.handback = revised.handback.body.sign(&key(8)).unwrap();
        assert!(revised.handback.authentic(&hosted.enforcer));
        assert!(check(&local, &grant, &revised).is_none());
    }
    let mut wrong = proof.clone();
    wrong.events[1].body.stop_revision = 2;
    wrong.events[1] = wrong.events[1].body.clone().sign(&key(7)).unwrap();
    assert!(check(&local, &grant, &wrong).is_none());
    let mut wrong = proof.clone();
    wrong.handback.body.observed = 125401;
    wrong.handback = wrong.handback.body.sign(&key(8)).unwrap();
    assert!(check(&local, &grant, &wrong).is_none());
    let mut foreign = grant.body.clone();
    foreign.attempt += 1;
    assert!(check(&local, &foreign.sign(&key(20)).unwrap(), &proof).is_none());
    local.stop_revision += 1;
    assert!(check(&local, &grant, &proof).is_none());
}
