use super::*;
use crate::managed::{Delivery, Ending, Event, Grant, Handback, Kind, Permit, Role, WritingProof};

#[test]
fn retain_signed_machine_evidence_without_sending_it_to_the_home_operator() {
    let l = rehearsal::Lab::new();
    let r = l.replay();
    let p = machine::provision(&l.s.route, r.job());
    let hosted = &p.machine.body.host;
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
    let check = |live: &LocalState<'_>, g: &Signed<Grant>, returned: &WritingProof| {
        let e = WritingEvidence {
            provision: &p,
            binding: &link,
            grant: g,
            permit: &permit,
            returned,
        };
        r.check_private(live, &e, &o, &[], 127000)
    };
    assert_eq!(check(&local, &grant, &proof).as_ref(), Some(w));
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
