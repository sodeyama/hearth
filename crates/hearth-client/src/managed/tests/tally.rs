use super::*;
use barrier::{bound, sign};

fn frozen() -> (Barrier, Barrier) {
    let a = bound();
    let mut b = a.clone();
    b.host.device = offer(1).device;
    b.host.instance = token(51);
    b.host.pool = hash(53);
    b.host.enforcer = key(54).public_key();
    b.grant = hash(55);
    b.reservation = hash(56);
    (a, b)
}

fn row(b: &Barrier) -> crate::device::Device {
    crate::device::Device {
        target: b.host.device.target.clone(),
        fingerprint: b.host.device.pairing.clone(),
        registered_at: START / 1000 - 100,
        revoked_at: None,
        last_seen: None,
        stop_revision: b.revision,
        closed_through: b.revision,
    }
}

#[test]
fn one_offline_machine_cannot_complete_a_stop_even_after_both_acks() {
    let (a, b) = frozen();
    let mut set = StopSet::freeze(START, vec![(a.clone(), 1), (b.clone(), 1)]).unwrap();
    let now = START + 51_000;
    let closed = row(&a);
    let mut lost = row(&b);
    lost.closed_through -= 1;
    assert!(set.observe(&lost, None, now));
    let exited = sign(&a, Stage::Exited);
    assert!(set.observe(&closed, Some(sign(&a, Stage::Interrupting)), now));
    assert_eq!(set.counts().interruption_pending, 1);
    assert!(set.observe(&closed, Some(exited.clone()), now));
    assert_eq!(set.counts().intake_closed, 1);
    assert_eq!(set.counts().execution_confirmed, 1);
    assert_eq!(set.counts().handback_confirmed, 0);
    assert_eq!(set.counts().total, 2);
    let other = row(&b);
    assert!(set.observe(&other, None, now));
    assert!(!set.observe(&other, Some(exited.clone()), now));
    assert!(set.observe(&closed, Some(sign(&a, Stage::Returned)), now));
    assert!(set.observe(&closed, Some(exited), now));
    assert!(!set.observe(&closed, Some(sign(&a, Stage::Uncertain)), now));
    let c = set.counts();
    assert_eq!(c.intake_closed, 2);
    assert_eq!(c.execution_confirmed, 1);
    assert_eq!(c.handback_confirmed, 1);
    assert_eq!(c.exit_unconfirmed, 1);
    assert_eq!(c.interruption_pending, 0);
    let mut proof = sign(&b, Stage::Returned);
    proof.report = proof.report.body.sign(&key(4)).unwrap();
    proof.seal = proof.seal.body.sign(&key(54)).unwrap();
    let mut wrong = other.clone();
    wrong.target.generation += 1;
    assert!(!set.observe(&wrong, Some(proof.clone()), now));
    assert_eq!(set.counts(), c);
    assert!(set.observe(&other, Some(proof), now));
    assert_eq!(set.counts().execution_confirmed, 2);
    assert_eq!(set.counts().handback_confirmed, 2);
    assert_eq!(set.counts().exit_unconfirmed, 0);
}

#[test]
fn no_aliases_conflicting_attempts_or_mixed_stops() {
    let (a, b) = frozen();
    let check = |right: Barrier| StopSet::freeze(START, vec![(a.clone(), 1), (right, 1)]).is_some();
    assert!(check(b.clone()));
    assert!(!check(a.clone()));
    assert!(!check(Barrier {
        revision: 4,
        ..b.clone()
    }));
    assert!(!check(Barrier {
        grant: a.grant.clone(),
        ..b.clone()
    }));
    let mut x = b;
    x.host.pool = a.host.pool.clone();
    assert!(!check(x));
    assert!(Counts::control_only(0, 0).is_none());
    assert!(Counts::control_only(2, 1).is_none());
    let c = Counts::control_only(2, 2).unwrap();
    assert_eq!(c.execution_confirmed, 0);
    assert_eq!(c.exit_unconfirmed, 2);
}
