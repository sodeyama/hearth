use super::super::trial::{Admission, Intent, Review as Draft, Support};
use super::*;

fn intent(plan: &OwnerPlan) -> Intent {
    Intent::prepare(
        plan,
        Draft {
            proposal: token(54),
            revision: 7,
            prepared_ms: START,
            deadline_ms: START + 300_000,
        },
        token(52),
        START + 150,
    )
    .unwrap()
}

pub(super) fn example() -> Admission {
    let (policy, mut plan, _, _) = plan::setup();
    let mut order = plan.order.body;
    order.runtime = OrderRuntime::Isolated {
        isolated: vec![policy.runtime],
    };
    plan.order = order.sign(&key(2)).unwrap();
    let request = intent(&plan);
    let evidence = [1, 3].map(|n| Support::attest(&request, &plan, &key(n), START + 175).unwrap());
    let expected = request.reference();
    Admission::approve(
        request,
        plan,
        evidence.to_vec(),
        &expected,
        &key(2),
        START + 176,
    )
    .unwrap()
}

#[test]
fn the_original_intent_requires_both_capabilities_and_separate_owner_confirmation() {
    let (_, ordinary, _, _) = plan::setup();
    let doc = example();
    let intent = doc.intent();
    assert!(
        Intent::prepare(
            &ordinary,
            intent.review.clone(),
            intent.request.clone(),
            intent.issued
        )
        .is_none()
    );
    assert_eq!(intent.expires, START + 300_000);
    let proof = doc.support.clone();
    let sign = |v, id: &str, key_number, at| {
        Admission::approve(
            intent.clone(),
            doc.plan.clone(),
            v,
            id,
            &key(key_number),
            at,
        )
    };
    let expected = intent.reference();
    assert!(sign(proof.clone(), &intent.review.proposal, 2, START + 190).is_none());
    assert!(sign(proof.clone(), &expected, 1, START + 190).is_none());
    assert!(sign(proof.clone(), &expected, 2, intent.expires).is_none());
    assert!(sign(proof.clone(), &expected, 2, START + 174).is_none());
    let mut early = proof.clone();
    early[0].body.signed_ms = intent.issued - 1;
    early[0] = early[0].body.clone().sign(&key(1)).unwrap();
    assert!(sign(early, &expected, 2, START + 175).is_none());
    let mut reversed = proof.clone();
    reversed.reverse();
    for wrong in [
        vec![],
        vec![proof[0].clone()],
        vec![proof[1].clone()],
        reversed,
    ] {
        assert!(sign(wrong, &expected, 2, START + 190).is_none());
    }
    assert!(Support::attest(intent, &doc.plan, &key(4), intent.issued).is_none());
    assert!(Support::attest(intent, &doc.plan, &key(1), intent.expires).is_none());
    let mut changed = intent.clone();
    changed.max_debit_ncu = 1;
    assert!(!changed.matches(&doc.plan));
    changed = intent.clone();
    changed.publish = true;
    assert!(!changed.matches(&doc.plan));
    changed = intent.clone();
    changed.version += 1;
    assert!(!changed.matches(&doc.plan));
}

#[test]
fn canonical_bytes_bind_original_inputs_and_every_signature() {
    let doc = example();
    let mut bytes = doc.verified_bytes().unwrap();
    assert_eq!(Admission::decode(&bytes), Some(doc.clone()));
    bytes.push(b'\n');
    assert!(Admission::decode(&bytes).is_none());
    let mut changed = doc.clone();
    changed.plan.manifest.push('\n');
    assert!(changed.verified_bytes().is_none());
    changed = doc.clone();
    changed.approval.body.intent.review.revision += 1;
    assert!(changed.verified_bytes().is_none());
    changed = doc.clone();
    changed.support[1].signature = doc.approval.signature.clone();
    assert!(changed.verified_bytes().is_none());
}

#[test]
fn the_owner_can_recover_a_receipt_after_expiry_only_with_a_fresh_bound_lookup() {
    use super::super::trial::{Answer, Receipt};
    let doc = example();
    let intent = doc.intent();
    let admitted = Receipt {
        request: intent.request.clone(),
        admission: doc.digest().unwrap(),
        job: intent.job.clone(),
        admitted: true,
        recorded_ms: START + 201,
    };
    let signed = admitted.clone().sign(&key(1)).unwrap();
    assert!(signed.matches(&doc));
    assert!(
        !Receipt {
            recorded_ms: doc.approval.body.approved_ms - 1,
            ..admitted.clone()
        }
        .sign(&key(1))
        .unwrap()
        .matches(&doc)
    );
    assert!(!admitted.clone().sign(&key(2)).unwrap().matches(&doc));
    let mut late = admitted;
    late.recorded_ms = intent.expires;
    assert!(!late.clone().sign(&key(1)).unwrap().matches(&doc));
    late.admitted = false;
    assert!(late.sign(&key(1)).unwrap().matches(&doc));
    let now = intent.expires + 50_000;
    assert!(doc.inquire(&key(1), token(73), now).is_none());
    assert!(doc.inquire(&key(2), intent.request.clone(), now).is_none());
    let query = doc.inquire(&key(2), token(73), now).unwrap();
    let mut wrong = query.body.clone();
    wrong.route = "ordinary".into();
    assert!(!wrong.sign(&key(2)).unwrap().current(now));
    assert!(!query.current(now - 10_001));
    assert!(!query.current(now + 10_001));
    assert!(query.current(now + 10_000));
    let second = doc.inquire(&key(2), token(74), now).unwrap();
    for item in [None, Some(signed)] {
        let answer = Answer {
            inquiry: query.body.reference(),
            receipt: item,
            issued: now + 8,
        };
        let mut wire = answer.clone().sign(&key(1)).unwrap();
        assert!(wire.answers(&doc, &query, now + 30));
        assert!(!wire.answers(&doc, &second, now + 30));
        assert!(!wire.answers(&doc, &query, now + 10_001));
        assert!(
            !answer
                .sign(&key(2))
                .unwrap()
                .answers(&doc, &query, now + 30)
        );
        wire.body.issued += 1;
        assert!(!wire.answers(&doc, &query, now + 30));
    }
}

#[test]
fn an_ordinary_worker_rejects_even_a_matching_grant_for_an_isolated_order() {
    let (p, original, request, mut d) = plan::setup();
    assert!(d.verify_own(&original, &p, &request).is_some());
    let plan = example().plan;
    let job = plan.verified().unwrap();
    let award = d.award.as_mut().unwrap();
    award.grant.body.order = plan.order.body.reference();
    award.grant = award.grant.body.clone().sign(&key(1)).unwrap();
    award.permit = grant::permits(&award.grant)[0].clone();
    d.answer.body.grant = award.grant.body.reference();
    d.answer.body.permit = award.permit.body.reference();
    d.answer = d.answer.body.sign(&key(1)).unwrap();
    let assignment = award.assignment(&job, &plan);
    assert!(assignment.selection(&owner()).is_some());
    assert!(assignment.selected(&owner()).is_none());
    assert!(d.authentic(&p.host, &request));
    assert!(d.verify_own(&plan, &p, &request).is_none());
}

#[test]
fn a_shorter_approved_interval_binds_every_support_statement() {
    let d = example();
    let mut shorter = d.intent().clone();
    shorter.expires = shorter.issued + 100;
    let at = shorter.expires - 1;
    assert!(shorter.matches(&d.plan));
    let sign = |proof, now| {
        Admission::approve(
            shorter.clone(),
            d.plan.clone(),
            proof,
            &shorter.reference(),
            &key(2),
            now,
        )
    };
    assert!(sign(d.support.clone(), at).is_none());
    let supports = [1, 3]
        .map(|n| Support::attest(&shorter, &d.plan, &key(n), at).unwrap())
        .to_vec();
    assert!(sign(supports.clone(), shorter.expires).is_none());
    let approved = sign(supports, at).unwrap();
    assert_eq!(approved.intent().expires, shorter.expires);
    assert!(approved.verified_bytes().is_some());
    for invalid in [shorter.issued - 1, shorter.issued, d.intent().expires + 1] {
        assert!(
            !Intent {
                expires: invalid,
                ..shorter.clone()
            }
            .matches(&d.plan)
        );
    }
}

#[test]
fn dispatch_needs_the_receipt_and_one_exact_offer_from_the_selected_host() {
    use crate::managed::trial::{
        DispatchAnswer, Endorsement, Receipt, Requirement, TrialPoll, TrialReply,
    };
    let (p, _, mut r, _) = plan::setup();
    let doc = example();
    let receipt = Receipt {
        request: doc.intent().request.clone(),
        admission: doc.digest().unwrap(),
        job: doc.intent().job.clone(),
        admitted: true,
        recorded_ms: START + 190,
    }
    .sign(&key(1))
    .unwrap();
    let endorsements = std::cell::Cell::new(0);
    let minimum = 5_000;
    let sign = |receipt: &Signed<Receipt>, r: Request, ms, n| {
        TrialPoll::sign(
            &doc,
            receipt,
            &p,
            r,
            Requirement {
                intent: token(91),
                minimum_ms: ms,
            },
            &key(n),
            |c, r| {
                endorsements.set(endorsements.get() + 1);
                Endorsement::attest(c, r, &key(21))
            },
        )
    };
    assert!(sign(&receipt, r.clone(), minimum, 3).is_none());
    r.hold.body.issued = START + 200;
    r.hold.body.memory_gib = p.memory_gib;
    r.hold = r.hold.body.sign(&key(21)).unwrap();
    r.poll.body.hold = r.hold.body.reference();
    r.poll.body.issued = START + 210;
    r.poll = r.poll.body.sign(&key(3)).unwrap();
    let no = Receipt {
        admitted: false,
        ..receipt.body.clone()
    }
    .sign(&key(1))
    .unwrap();
    assert!(sign(&no, r.clone(), minimum, 3).is_none());
    for (ms, n) in [
        (0, 3),
        (299_790, 3),
        (60_000, 3),
        (u64::MAX, 3),
        (minimum, 2),
        (minimum, 4),
    ] {
        assert!(sign(&receipt, r.clone(), ms, n).is_none());
    }
    assert_eq!(endorsements.get(), 0);
    let poll = sign(&receipt, r.clone(), minimum, 3).unwrap();
    assert_eq!(endorsements.get(), 1);
    check_granted_delivery(&poll, &doc, &receipt, &p);
    assert!(poll.matches(&doc, &receipt, &p));
    let answer = Allocation {
        poll: r.poll.body.reference(),
        outcome: Outcome::Waiting,
        grant: String::new(),
        permit: String::new(),
        decided: START + 250,
    }
    .sign(&key(1))
    .unwrap();
    let confirmation = DispatchAnswer {
        dispatch: poll.claim.body.reference(),
        allocation: answer.body.reference(),
    }
    .sign(&key(1))
    .unwrap();
    let value = TrialReply {
        confirmation,
        decision: Disposition {
            answer,
            award: None,
        },
    };
    assert!(value.matches(&poll, &doc, &receipt, &p));
    let different = sign(&receipt, r, minimum + 1, 3).unwrap();
    assert!(!value.matches(&different, &doc, &receipt, &p));
    check_dispatch_lookup(&doc, &receipt, &p, &poll, &different, &value);
    let mut wrong = poll.clone();
    wrong.endorsement = different.endorsement;
    assert!(!wrong.authentic());
    assert!(Endorsement::attest(&poll.claim, &poll.request, &key(3)).is_none());
    wrong.endorsement = poll.endorsement.body.clone().sign(&key(3)).unwrap();
    assert!(!wrong.authentic());
    assert!(!value.matches(&poll, &doc, &no, &p));
    let mut swapped = poll;
    swapped.claim.body.order = hash(82);
    swapped.claim = swapped.claim.body.sign(&key(3)).unwrap();
    assert!(!swapped.authentic());
    swapped.endorsement = Endorsement::attest(&swapped.claim, &swapped.request, &key(21)).unwrap();
    assert!(swapped.authentic());
    assert!(!swapped.matches(&doc, &receipt, &p));
}

fn check_dispatch_lookup(
    doc: &Admission,
    receipt: &Signed<crate::managed::trial::Receipt>,
    policy: &Policy,
    poll: &crate::managed::trial::TrialPoll,
    different: &crate::managed::trial::TrialPoll,
    value: &crate::managed::trial::TrialReply,
) {
    use crate::managed::trial::DispatchStatus;
    let now = poll.request.hold.body.expires + 5000;
    let inquire = |id, at, n| poll.inquire(id, at, &key(n));
    let query = inquire(token(92), now, 3).unwrap();
    assert!(query.current(poll, now));
    assert!(!query.current(different, now));
    assert!(!query.current(poll, now + 10_001));
    assert!(inquire(token(92), now, 21).is_none());
    assert!(inquire(token(92), poll.request.poll.body.issued - 1, 3).is_none());
    for id in [
        poll.claim.body.intent.clone(),
        poll.request.poll.body.id.clone(),
        String::new(),
    ] {
        assert!(inquire(id, now, 3).is_none());
    }
    let other = inquire(token(93), now, 3).unwrap();
    let answer = |decision, at, n| {
        DispatchStatus {
            lookup: query.body.reference(),
            dispatch: poll.claim.body.reference(),
            issued: at,
            decision,
        }
        .sign(&key(n))
        .unwrap()
    };
    for body in [None, Some(value.clone())] {
        let reply = answer(body.clone(), now, 1);
        assert!(reply.answers(poll, &query, now, doc, receipt, policy));
        assert!(!reply.answers(different, &query, now, doc, receipt, policy));
        assert!(!reply.answers(poll, &other, now, doc, receipt, policy));
        assert!(!reply.answers(poll, &query, now + 10_001, doc, receipt, policy));
        assert!(
            !answer(body.clone(), now + 10_001, 1).answers(poll, &query, now, doc, receipt, policy)
        );
        assert!(!answer(body, now, 3).answers(poll, &query, now, doc, receipt, policy));
        let mut wrong = receipt.clone();
        wrong.body.admitted = false;
        assert!(!reply.answers(poll, &query, now, doc, &wrong, policy));
        let mut broken = reply;
        broken.body.decision = if broken.body.decision.is_none() {
            Some(value.clone())
        } else {
            None
        };
        assert!(!broken.answers(poll, &query, now, doc, receipt, policy));
    }
    let mut invalid = value.clone();
    invalid.decision.answer.body.decided += 1;
    assert!(!answer(Some(invalid), now, 1).answers(poll, &query, now, doc, receipt, policy));
    let mut mismatch = query.body.clone();
    mismatch.body = hash(99);
    assert!(!mismatch.sign(&key(3)).unwrap().current(poll, now));
    let early = value.decision.answer.body.decided - 1;
    let early_query = inquire(token(94), early, 3).unwrap();
    let mut late = answer(Some(value.clone()), early, 1).body;
    late.lookup = early_query.body.reference();
    assert!(
        !late
            .sign(&key(1))
            .unwrap()
            .answers(poll, &early_query, early, doc, receipt, policy)
    );
}

fn check_granted_delivery(
    poll: &crate::managed::trial::TrialPoll,
    doc: &Admission,
    receipt: &Signed<crate::managed::trial::Receipt>,
    policy: &Policy,
) {
    use crate::managed::trial::{DispatchAnswer, DispatchStatus, TrialReply};
    let at = START + 250;
    let challenge = poll.inquire(token(80), at + 500, &key(3)).unwrap();
    for (remaining, other_order, other_job, ok) in [
        (5_001, false, false, true),
        (5_000, false, false, false),
        (4_999, false, false, false),
        (5_001, true, false, false),
        (5_001, false, true, false),
    ] {
        let (_, _, _, mut decision) = plan::setup();
        let a = decision.award.as_mut().unwrap();
        if other_job {
            a.task.job = token(81);
        }
        let g = &mut a.grant.body;
        g.order = if other_order {
            hash(83)
        } else {
            doc.intent().order.clone()
        };
        g.task = a.task.digest().unwrap();
        g.issued = at;
        a.grant = g.clone().sign(&key(1)).unwrap();
        let reference = a.grant.body.reference();
        a.permit = Permit {
            grant: reference.clone(),
            sequence: 1,
            predecessor: reference.clone(),
            issued: at,
            expires: at + remaining,
        }
        .sign(&key(1))
        .unwrap();
        let grant_matches = poll.matches_award(doc, receipt, policy, a);
        decision.answer = Allocation {
            poll: poll.request.poll.body.reference(),
            outcome: Outcome::Granted,
            grant: reference,
            permit: a.permit.body.reference(),
            decided: at,
        }
        .sign(&key(1))
        .unwrap();
        assert!(decision.authentic(&policy.host, &poll.request));
        assert_eq!(grant_matches, ok);
        let confirmation = DispatchAnswer {
            dispatch: poll.claim.body.reference(),
            allocation: decision.answer.body.reference(),
        }
        .sign(&key(1))
        .unwrap();
        let answer = TrialReply {
            confirmation,
            decision,
        };
        assert_eq!(answer.matches(poll, doc, receipt, policy), ok);
        let status = DispatchStatus {
            lookup: challenge.body.reference(),
            dispatch: poll.claim.body.reference(),
            issued: at + 501,
            decision: Some(answer),
        }
        .sign(&key(1))
        .unwrap();
        assert_eq!(
            status.answers(poll, &challenge, at + 502, doc, receipt, policy),
            ok
        );
    }
}
