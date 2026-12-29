use super::*;
use hearth_client::{
    document::Signed,
    managed::{Offer, Policy, Role},
};
use hearth_core::WorkloadPrimitive;

pub(super) fn permission(pin: &Host, n: u8, revision: u32) -> (Policy, Signed<Offer>) {
    let policy = Policy {
        host: pin.clone(),
        requester: pin.owner.clone(),
        role: Role::Generate,
        primitive: WorkloadPrimitive::EvalShard,
        runtime: format!("hearth/mlx-lm@sha256:{}", hash(12)),
        model: hash(15),
        memory_gib: 6,
        slots: 1,
        revision,
        local_barrier: 1,
        stop_revision: 0,
        begins: BASE,
        ends: BASE + 900_000,
    };
    let signed = Offer {
        owner: pin.owner.clone(),
        device: pin.device.clone(),
        instance: pin.instance.clone(),
        local_barrier: 1,
        stop_revision: 0,
        consent_revision: revision,
        policy: policy.digest().unwrap(),
        id: id(100 + n + 10 * revision as u8),
        issued: BASE + 100 * i64::from(revision),
        expires: BASE + 900_000,
    }
    .sign(&key(n + 3))
    .unwrap();
    (policy, signed)
}

#[test]
fn only_the_latest_permission_survives_rotation_restart_and_withdrawal() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (pin, r) = lab.install(1);
    let (p, a) = permission(&pin, 1, 1);
    assert!(b.record_permission_at(&p, &a, || BASE + 100).is_err());
    assert!(b.enroll_execution_at(&pin, &r, || BASE + 2).unwrap());
    assert!(b.record_permission_at(&p, &a, || BASE + 99).is_err());
    assert!(b.record_permission_at(&p, &a, || BASE + 100).unwrap());
    assert!(!b.record_permission_at(&p, &a, || BASE + 101).unwrap());
    let (q, s) = permission(&pin, 1, 2);
    let mut reuse = s.clone();
    reuse.body.id = a.body.id.clone();
    reuse = reuse.body.sign(&key(4)).unwrap();
    assert!(b.record_permission_at(&q, &reuse, || BASE + 201).is_err());
    assert!(!b.record_permission_at(&p, &a, || BASE + 202).unwrap());
    assert!(b.record_permission_at(&q, &s, || BASE + 205).unwrap());
    assert!(b.record_permission_at(&p, &a, || BASE + 206).is_err());
    assert!(
        b.withdraw_permission_at(&pin, &a.body.reference(), || BASE + 210)
            .is_err()
    );
    let cfg = b.config.clone();
    drop(lab.broker);
    let b = Broker::open(cfg).unwrap().with_device_control().unwrap();
    assert!(!b.record_permission_at(&q, &s, || BASE + 299).unwrap());
    assert!(
        b.withdraw_permission_at(&pin, &s.body.reference(), || BASE + 301)
            .unwrap()
    );
    assert!(
        !b.withdraw_permission_at(&pin, &s.body.reference(), || BASE + 302)
            .unwrap()
    );
    assert!(b.record_permission_at(&q, &s, || BASE + 303).is_err());
    let (r3, o3) = permission(&pin, 1, 3);
    assert!(b.record_permission_at(&r3, &o3, || BASE + 350).is_err());
    let (r4, o4) = permission(&pin, 1, 4);
    assert!(b.record_permission_at(&r4, &o4, || BASE + 400).unwrap());
}

#[test]
fn no_implicit_offer_from_a_setup_or_control_key() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (pin, r) = lab.install(1);
    b.enroll_execution_at(&pin, &r, || BASE + 2).unwrap();
    let (p, s) = permission(&pin, 1, 1);
    for n in [2, 31, 51, 90] {
        assert!(
            b.record_permission_at(&p, &s.body.clone().sign(&key(n)).unwrap(), || BASE + 102)
                .is_err()
        );
    }
    let mut edited = p.clone();
    edited.memory_gib = 12;
    assert!(b.record_permission_at(&edited, &s, || BASE + 103).is_err());
    assert!(b.record_permission_at(&p, &s, || BASE + 104).unwrap());
    b.transact(|db| {
        db.execute("UPDATE owner_devices SET stop_revision=1", [])?;
        Ok(())
    })
    .unwrap();
    let (q, t) = permission(&pin, 1, 2);
    assert!(b.record_permission_at(&q, &t, || BASE + 200).is_err());
    assert!(
        b.withdraw_permission_at(&pin, &s.body.reference(), || BASE + 210)
            .unwrap()
    );
}

#[test]
fn rollback_cannot_reject_a_withdrawal_or_restore_an_old_offer() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (pin, r) = lab.install(1);
    b.enroll_execution_at(&pin, &r, || BASE + 2).unwrap();
    let (p, s) = permission(&pin, 1, 1);
    let late = || {
        assert!(b.db.try_lock().is_err());
        s.body.expires
    };
    assert!(b.record_permission_at(&p, &s, late).is_err());
    b.record_permission_at(&p, &s, || BASE + 100).unwrap();
    assert!(
        b.withdraw_permission_at(&pin, &s.body.reference(), || BASE + 99)
            .unwrap()
    );
    assert!(b.record_permission_at(&p, &s, || BASE + 210).is_err());
    let (next, fresh) = permission(&pin, 1, 3);
    assert!(
        b.record_permission_at(&next, &fresh, || BASE + 301)
            .unwrap()
    );
}
