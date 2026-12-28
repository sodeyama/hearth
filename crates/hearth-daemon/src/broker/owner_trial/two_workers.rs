use super::{
    allocation::{Failure, Request},
    journal::time,
    outbox::Outbox,
    registry::{Lab, START},
    reservation::Token,
    wire::{Record, id},
    worker::Worker,
};
use hearth_client::device::{Command, Scope};

#[test]
fn only_the_affected_worker_loses_authority_and_a_shard_moves_only_after_expiry() {
    let mut home = Lab::new();
    let before = home.accounts();
    let mut a = Worker::enroll(&home, 1, 1, 1, START);
    let mut b = Worker::enroll(&home, 2, 1, 2, START);
    let mut c = Worker::enroll(&home, 3, 1, 3, START);
    let t = time(0);
    let first = home.consent(&mut a, 1, 1, t);
    let second = home.consent(&mut b, 2, 2, t);
    let third = home.consent(&mut c, 3, 3, t);
    let plan = home.order(5, &[&second, &first], t);
    let order = home.submit(&plan, t).unwrap();
    let root = tempfile::tempdir().unwrap();
    let queue_a = Outbox::open(&root.path().join("a.db"));
    let queue_b = Outbox::open(&root.path().join("b.db"));
    let excluded = Token::new(3, &third, 3, t, time(20));
    assert!(home.reserve(&excluded, t));
    assert_eq!(
        home.allocate(&Request::new(&excluded, &plan, 0), t),
        Err(Failure::Refused)
    );
    let x = Token::new(1, &first, 1, t, time(20));
    let y = Token::new(2, &second, 2, t, time(20));
    assert!(home.reserve(&x, t) && home.reserve(&y, t));
    let left = home.allocate(&Request::new(&x, &plan, 0), t).unwrap();
    let right = home.allocate(&Request::new(&y, &plan, 1), t).unwrap();
    assert!(queue_a.run(&a, &home, &right, t).is_none());
    queue_a.run(&a, &home, &left, t).unwrap();
    queue_b.run(&b, &home, &right, t).unwrap();
    let ack = queue_a.send(&a, &home, &x.lease, t).unwrap();
    assert!(queue_a.confirm(&a, &x.lease, &ack));
    let ack = queue_b.send(&b, &home, &y.lease, t).unwrap();
    assert!(queue_b.confirm(&b, &y.lease, &ack));
    let t = time(1);
    let interrupted = Token::new(4, &first, 1, t, time(10));
    assert!(home.reserve(&interrupted, t));
    let active = home
        .allocate(&Request::new(&interrupted, &plan, 2), t)
        .unwrap();
    queue_a.run(&a, &home, &active, t).unwrap();
    assert_eq!(queue_a.queued(), 1);
    home.control(
        Command::Stop {
            request_id: id(80),
            scope: Scope::One {
                target: first.body.target.clone(),
            },
        },
        time(2).wall,
    );
    assert_eq!(a.closed, 0);
    assert!(
        queue_a
            .send(&a, &home, &interrupted.lease, time(2))
            .is_none()
    );
    let next = Token::new(5, &second, 2, time(2), time(8));
    assert!(home.reserve(&next, time(2)));
    let last = home
        .allocate(&Request::new(&next, &plan, 3), time(2))
        .unwrap();
    queue_b.run(&b, &home, &last, time(2)).unwrap();
    let receipt = queue_b.send(&b, &home, &next.lease, time(2)).unwrap();
    assert!(queue_b.confirm(&b, &next.lease, &receipt));
    let too_early = Token::new(6, &second, 2, time(2), time(10));
    assert!(home.reserve(&too_early, time(2)));
    assert_eq!(
        home.allocate(&Request::new(&too_early, &plan, 2), time(2)),
        Err(Failure::Refused)
    );
    a.synchronize(&home, time(3)).unwrap();
    assert!(a.closed > 0 && a.barrier > 0);
    assert_eq!(b.closed, 0);
    let before_retry = home.snapshot().inspect(&home.pin, &id(5)).unwrap();
    assert_eq!(before_retry.provisional.len(), 3);
    let t = time(10);
    assert!(!home.reserve(&Token::new(7, &first, 1, t, time(20)), t));
    let replacement = home.consent(&mut a, 4, 1, t);
    assert_ne!(replacement.body.reference(), first.body.reference());
    let changed = Token::new(7, &replacement, 1, t, time(20));
    assert!(home.reserve(&changed, t));
    assert_eq!(
        home.allocate(&Request::new(&changed, &plan, 2), t),
        Err(Failure::Refused)
    );
    let final_slot = Token::new(8, &second, 2, t, time(20));
    assert!(home.reserve(&final_slot, t));
    let final_grant = home
        .allocate(&Request::new(&final_slot, &plan, 2), t)
        .unwrap();
    assert_eq!(final_grant.body.attempt, 2);
    queue_b.run(&b, &home, &final_grant, t).unwrap();
    let receipt = queue_b.send(&b, &home, &final_slot.lease, t).unwrap();
    assert!(queue_b.confirm(&b, &final_slot.lease, &receipt));
    assert!(queue_a.send(&a, &home, &interrupted.lease, t).is_none());
    assert_eq!((queue_a.queued(), queue_b.queued()), (1, 0));
    home.restart(t);
    assert!(home.reconcile(t));
    let view = home.snapshot().inspect(&home.pin, &id(5)).unwrap();
    assert_eq!(view.order, order);
    assert_eq!((view.provisional.len(), view.attempts.len()), (4, 5));
    let early = &view.attempts[&(2, 1)];
    assert_eq!(early.identity, a.witness);
    assert_eq!(early.offer, first);
    assert_eq!(early.grant, active);
    assert_eq!(early.result, None);
    let retry = &view.attempts[&(2, 2)];
    assert_eq!(retry.identity, b.witness);
    assert_eq!(retry.offer, second);
    assert_eq!(retry.grant, final_grant);
    let (answer, accepted) = retry.result.as_ref().unwrap();
    assert_eq!(accepted, &receipt);
    assert_eq!(accepted.body.result, answer.body.reference());
    assert_eq!(answer.body.grant, final_grant.body.reference());
    assert!(
        view.attempts
            .values()
            .all(|item| item.identity.pairing.target != third.body.target)
    );
    assert_eq!(view.instruction, plan);
    view.show();
    let mut broken = home.snapshot();
    broken
        .results
        .get_mut(&final_slot.lease)
        .unwrap()
        .acceptance
        .signature
        .clear();
    assert!(broken.inspect(&home.pin, &id(5)).is_none());
    let mut wrong = home.snapshot();
    wrong
        .issues
        .get_mut(&interrupted.lease)
        .unwrap()
        .request
        .job = id(99);
    assert!(wrong.inspect(&home.pin, &id(5)).is_none());
    assert_eq!(home.independent(), 0);
    assert_eq!(home.accounts(), before);
}
