use super::*;

pub(super) fn policy() -> Policy {
    Policy {
        host: binding::example().0,
        requester: owner(),
        role: Role::Generate,
        primitive: hearth_core::WorkloadPrimitive::EvalShard,
        runtime: task::writer().runtime,
        model: manifest::approved().model().into(),
        memory_gib: 2,
        slots: 1,
        revision: 3,
        local_barrier: 1,
        stop_revision: 2,
        begins: START,
        ends: START + 900_000,
    }
}
pub(super) fn approved(policies: &[Policy]) -> (ApprovedJob, Vec<Signed<Offer>>, Signed<Order>) {
    let devices: Vec<_> = policies.iter().map(|p| p.host.device.clone()).collect();
    let old = scope(&owner(), &[offer(0).device], &token(9)).unwrap();
    let new = scope(&owner(), &devices, &token(9)).unwrap();
    let job = manifest::authorizes(&manifest::RAW.replace(&old, &new)).unwrap();
    let list: Vec<_> = policies
        .iter()
        .enumerate()
        .map(|(i, p)| {
            Offer {
                device: p.host.device.clone(),
                instance: p.host.instance.clone(),
                policy: p.digest().unwrap(),
                ..offer(i as u8)
            }
            .sign(&key(3 + i as u8))
            .unwrap()
        })
        .collect();
    let mut draft = order(&list);
    draft.job = job.id().into();
    draft.manifest = job.digest().into();
    (job, list, draft.sign(&key(2)).unwrap())
}
#[test]
fn exact_local_policy_is_required_for_every_machine() {
    let a = policy();
    let mut b = a.clone();
    b.host.device = offer(1).device;
    b.host.enforcer = key(55).public_key();
    b.host.instance = token(56);
    b.host.pool = hash(57);
    let list = [a.clone(), b.clone()];
    let (job, offers, order) = approved(&list);
    let allowed =
        |policies: &[Policy]| order.permitted(&owner(), &job, &offers, Some(&token(9)), policies);
    assert!(allowed(&list));
    assert!(!allowed(&[]));
    assert!(!allowed(&list[..1]));
    let mut other = list.clone();
    other.swap(0, 1);
    assert!(!allowed(&other));
    for change in [
        Policy {
            model: hash(38),
            ..b.clone()
        },
        Policy {
            memory_gib: 1,
            ..b.clone()
        },
        Policy {
            slots: 2,
            ..b.clone()
        },
        Policy {
            local_barrier: 2,
            ..b.clone()
        },
        Policy {
            stop_revision: 1,
            ..b.clone()
        },
        Policy {
            revision: 4,
            ..b.clone()
        },
        Policy {
            ends: START + 400_000,
            ..b.clone()
        },
        Policy {
            primitive: hearth_core::WorkloadPrimitive::DataSynth,
            ..b.clone()
        },
        Policy {
            role: Role::Score,
            ..b.clone()
        },
    ] {
        assert!(!allowed(&[a.clone(), change]));
    }
    b.host.pool = a.host.pool.clone();
    let alias = [a, b];
    let (job, offers, order) = approved(&alias);
    assert!(!order.permitted(&owner(), &job, &offers, Some(&token(9)), &alias));
}

#[test]
fn a_matching_signature_cannot_override_model_time_or_memory_requirements() {
    let p = policy();
    assert_eq!(
        p.digest().unwrap(),
        "8841694d5c4a447a6c5e7f59ae1f9473ba30d7999b65c4386127eb7284bc6f9d"
    );
    for change in [
        Policy {
            model: hash(38),
            ..p.clone()
        },
        Policy {
            memory_gib: 1,
            ..p.clone()
        },
        Policy {
            ends: START + 400_000,
            ..p.clone()
        },
        Policy {
            begins: START + 1,
            ..p.clone()
        },
        Policy {
            primitive: hearth_core::WorkloadPrimitive::DataSynth,
            ..p.clone()
        },
    ] {
        let list = [change];
        let (job, offers, order) = approved(&list);
        assert!(order.approved_for(&owner(), &job, &offers, Some(&token(9))));
        assert!(!order.permitted(&owner(), &job, &offers, Some(&token(9)), &list));
    }
}
