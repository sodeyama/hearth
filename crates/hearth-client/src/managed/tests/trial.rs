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
