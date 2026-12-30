use super::*;
use crate::auth::manifest_payload;

pub(super) fn setup() -> (Policy, OwnerPlan, Request, Disposition) {
    let p = policy::policy();
    let (job, offers, order) = policy::approved(std::slice::from_ref(&p));
    let t = manifest::writer(&job);
    let salt = token(9);
    let raw = manifest::RAW.replace(
        &scope(&owner(), &[offer(0).device], &salt).unwrap(),
        &scope(&owner(), std::slice::from_ref(&p.host.device), &salt).unwrap(),
    );
    let signature = key(2).sign(&manifest_payload("home.example", &raw));
    let plan = OwnerPlan {
        manifest: raw,
        signature,
        salt,
        order,
        offers,
    };
    let mut req = poll::request();
    req.hold.body.host = p.host.clone();
    req.hold.body.offer = plan.offers[0].body.reference();
    req.hold = req.hold.body.sign(&key(21)).unwrap();
    req.poll.body.offer = req.hold.body.offer.clone();
    req.poll.body.hold = req.hold.body.reference();
    req.poll = req.poll.body.sign(&key(3)).unwrap();
    let grant = Grant {
        task: t.digest().unwrap(),
        offer: req.poll.body.offer.clone(),
        order: plan.order.body.reference(),
        ..grant::assigned().2.body
    }
    .sign(&key(1))
    .unwrap();
    let permit = grant::permits(&grant)[0].clone();
    let answer = Allocation {
        poll: req.poll.body.reference(),
        outcome: Outcome::Granted,
        grant: grant.body.reference(),
        permit: permit.body.reference(),
        decided: grant.body.issued,
    }
    .sign(&key(1))
    .unwrap();
    let award = Award {
        task: t,
        grant,
        permit,
    };
    (
        p,
        plan,
        req,
        Disposition {
            answer,
            award: Some(award),
        },
    )
}

#[test]
fn a_valid_assignment_requires_the_original_signed_plan_and_policy() {
    let (p, plan, req, d) = setup();
    assert!(d.verify_own(&plan, &p, &req).is_some());
    let mut other = plan.clone();
    other.manifest.push('\n');
    assert!(d.verify_own(&other, &p, &req).is_none());
    let mut other = plan.clone();
    other.salt = token(41);
    assert!(d.verify_own(&other, &p, &req).is_none());
    let mut changed = p.clone();
    changed.revision += 1;
    assert!(d.verify_own(&plan, &changed, &req).is_none());
    let mut edited = d.clone();
    edited.award.as_mut().unwrap().task.end -= 1;
    assert!(!edited.authentic(&p.host, &req));
    edited.award = None;
    assert!(!edited.authentic(&p.host, &req));
    let mut r = req;
    r.hold.body.memory_gib = 1;
    r.hold = r.hold.body.sign(&key(21)).unwrap();
    r.poll.body.hold = r.hold.body.reference();
    r.poll = r.poll.body.sign(&key(3)).unwrap();
    let mut small = d;
    small.answer.body.poll = r.poll.body.reference();
    small.answer = small.answer.body.sign(&key(1)).unwrap();
    assert!(small.authentic(&p.host, &r));
    assert!(small.verify_own(&plan, &p, &r).is_none());
}
