use super::*;
use crate::device::{Device as Registered, Pairing};

pub(super) fn example() -> (Host, Registered, Registration) {
    let p = Pairing::issue(
        &owner().member,
        &owner().guild.key,
        offer(0).device.target,
        &token(39),
        &key(35),
        START / 1000 - 10,
    )
    .unwrap();
    let row = Registered {
        target: p.target.clone(),
        fingerprint: p.fingerprint(),
        registered_at: START / 1000 - 9,
        revoked_at: None,
        last_seen: Some(START / 1000),
        stop_revision: 2,
        closed_through: 2,
    };
    let mut host = barrier::bound().host;
    host.device.pairing = p.fingerprint();
    let binding = Binding {
        host: host.clone(),
        control: p.device_key.clone(),
        id: token(41),
        issued: START,
        expires: START + 900_000,
    }
    .sign(&key(3))
    .unwrap();
    let approval = Enrollment {
        binding: binding.body.reference(),
        issued: START + 1,
    }
    .sign(&key(2))
    .unwrap();
    (
        host,
        row,
        Registration {
            pairing: p,
            binding,
            approval,
        },
    )
}

#[test]
fn possession_and_current_owner_confirmation_are_separate_decisions() {
    let (host, row, r) = example();
    let v: Value = serde_json::from_str(include_str!("binding.json")).unwrap();
    check(&v, "binding", &r.binding, 3);
    check(&v, "enrollment", &r.approval, 2);
    let matches = |r: &Registration| r.matches(&host, &row, START + 100);
    assert!(matches(&r));
    assert!(!r.matches(&host, &row, START));
    assert!(r.matches(&host, &row, START + 899_999));
    assert!(!r.matches(&host, &row, START + 900_000));
    for n in [1, 2, 21, 35] {
        let mut other = r.clone();
        other.binding = other.binding.body.sign(&key(n)).unwrap();
        assert!(!matches(&other));
    }
    for n in [1, 3, 21, 35] {
        let mut other = r.clone();
        other.approval = other.approval.body.sign(&key(n)).unwrap();
        assert!(!matches(&other));
    }
    let mut replacement = host.clone();
    replacement.pool = hash(62);
    assert!(!r.matches(&replacement, &row, START + 100));
    let mut previous = row.clone();
    previous.target.generation += 1;
    assert!(!r.matches(&host, &previous, START + 100));
    previous = row.clone();
    previous.revoked_at = Some(START / 1000);
    assert!(!r.matches(&host, &previous, START + 100));
    previous = row.clone();
    previous.registered_at = r.pairing.issued - 1;
    assert!(!r.matches(&host, &previous, START + 100));
}

#[test]
fn the_control_key_cannot_be_promoted_to_an_execution_key() {
    let (mut host, row, mut r) = example();
    host.device.execution = key(35).public_key();
    r.binding.body.host = host.clone();
    r.binding = r.binding.body.sign(&key(35)).unwrap();
    r.approval.body.binding = r.binding.body.reference();
    r.approval = r.approval.body.sign(&key(2)).unwrap();
    assert!(!r.matches(&host, &row, START + 100));
    let (host, row, mut renewed) = example();
    renewed.binding.body.id = token(49);
    renewed.binding = renewed.binding.body.sign(&key(3)).unwrap();
    assert!(!renewed.matches(&host, &row, START + 100));
}

#[test]
fn a_separate_execution_key_proves_the_reviewed_generation_before_owner_confirmation() {
    let (pin, row, proof) = example();
    let issue = |pin: &Host, n: u8, at: i64| {
        BindingRequest::issue(proof.pairing.clone(), pin, &key(n), token(41), at)
    };
    let request = issue(&pin, 3, START).unwrap();
    assert_eq!(request.binding, proof.binding);
    for wrong in [1, 2, 21, 35] {
        assert!(issue(&pin, wrong, START).is_none());
    }
    assert!(issue(&pin, 3, i64::MAX).is_none());
    let mut modified = pin.clone();
    modified.device.target.generation += 1;
    assert!(issue(&modified, 3, START).is_none());
    let mut modified = pin.clone();
    modified.owner.guild.key = key(84).public_key();
    assert!(issue(&modified, 3, START).is_none());
    let expected = request.review(&pin, &row, START).unwrap();
    let approval = |host: &Host, row: &Registered, expected: &str, n: u8, at: i64| {
        request.confirm(host, row, expected, &key(n), at)
    };
    assert_eq!(approval(&pin, &row, &expected, 2, START + 1), Some(proof));
    assert!(approval(&pin, &row, &hash(6), 2, START + 1).is_none());
    for wrong in [1, 3, 21, 35] {
        assert!(approval(&pin, &row, &expected, wrong, START + 1).is_none());
    }
    let mut host = pin.clone();
    host.pool = hash(99);
    assert!(approval(&host, &row, &expected, 2, START + 1).is_none());
    host = pin.clone();
    host.enforcer = key(88).public_key();
    assert!(approval(&host, &row, &expected, 2, START + 1).is_none());
    let mut changed = row.clone();
    changed.stop_revision += 1;
    assert!(approval(&pin, &changed, &expected, 2, START + 1).is_none());
    changed = row.clone();
    changed.revoked_at = Some(START / 1000);
    assert!(approval(&pin, &changed, &expected, 2, START + 1).is_none());
    changed = row.clone();
    let stale = START + crate::device::FRESH * 1000;
    assert!(approval(&pin, &changed, &expected, 2, stale - 1).is_some());
    assert!(approval(&pin, &changed, &expected, 2, stale).is_none());
    changed.last_seen = Some((START + MAX_LIFETIME - 1) / 1000);
    assert!(approval(&pin, &changed, &expected, 2, START + MAX_LIFETIME - 1).is_some());
    assert!(approval(&pin, &changed, &expected, 2, START + MAX_LIFETIME).is_none());
}
