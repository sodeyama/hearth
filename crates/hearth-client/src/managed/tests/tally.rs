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

#[test]
fn only_the_original_ordered_stop_set_can_be_opened() {
    let (a, b) = frozen();
    let targets = vec![(a.clone(), 1), (b.clone(), 2)];
    let mut rows = vec![row(&a), row(&b)];
    rows[1].closed_through = 0;
    let stamp = StopStamp::capture(START, &targets)
        .unwrap()
        .sign(&key(1))
        .unwrap();
    let open = |s: &Signed<StopStamp>, t: &[(Barrier, u32)], r: &[crate::device::Device]| {
        s.open_set(&owner(), &a.request, a.revision, t, r, START + 1)
    };
    let set = open(&stamp, &targets, &rows).unwrap();
    assert_eq!(set.counts(), Counts::control_only(1, 2).unwrap());
    assert!(open(&stamp, &targets, &rows[..1]).is_none());
    assert!(open(&stamp, &targets[..1], &rows[..1]).is_none());
    assert!(open(&stamp, &targets, &[row(&b), row(&a)]).is_none());
    assert!(open(&stamp.body.clone().sign(&key(2)).unwrap(), &targets, &rows).is_none());
    assert!(
        stamp
            .open_set(&owner(), &a.request, a.revision + 1, &targets, &rows, START)
            .is_none()
    );
    assert!(
        stamp
            .open_set(&owner(), &token(78), a.revision, &targets, &rows, START)
            .is_none()
    );
    assert!(
        stamp
            .open_set(&owner(), &a.request, a.revision, &targets, &rows, START - 1)
            .is_none()
    );
    let mut changed = targets.clone();
    changed[0].1 = 0;
    assert!(open(&stamp, &changed, &rows).is_none());
    changed = targets.clone();
    changed[1].0.host.instance = token(78);
    assert!(open(&stamp, &changed, &rows).is_none());
    changed.reverse();
    assert!(StopStamp::capture(START, &changed).is_none());
    rows[1].target.generation += 1;
    assert!(open(&stamp, &targets, &rows).is_none());
}

#[test]
fn the_maximum_control_inventory_fits_one_signed_stop_stamp() {
    let mut pairs = Vec::new();
    for n in 0..crate::device::MAX_DEVICES as u8 {
        let mut b = bound();
        b.host.device.target.id = token(n);
        b.host.device.execution = key(64 + n).public_key();
        b.host.enforcer = key(140 + n).public_key();
        b.host.device.pairing = hash(16 + n);
        b.host.pool = hash(80 + n);
        b.host.instance = token(n);
        b.grant.clear();
        b.attempt = 0;
        b.reservation.clear();
        pairs.push((b, u32::MAX));
    }
    let stamp = StopStamp::capture(START, &pairs)
        .unwrap()
        .sign(&key(1))
        .unwrap();
    let data = serde_json::to_vec(&stamp).unwrap();
    assert_eq!(decode::<Signed<StopStamp>>(&data).unwrap(), stamp);
    let rows = pairs.iter().map(|(b, _)| row(b)).collect::<Vec<_>>();
    let b = &pairs[0].0;
    assert_eq!(
        stamp
            .open_set(&owner(), &b.request, b.revision, &pairs, &rows, START)
            .unwrap()
            .counts()
            .total,
        crate::device::MAX_DEVICES
    );
    pairs.push(pairs[0].clone());
    assert!(StopStamp::capture(START, &pairs).is_none());
}
