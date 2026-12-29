use super::*;

pub(super) fn bound() -> Barrier {
    Barrier {
        host: Host {
            owner: owner(),
            device: offer(0).device,
            enforcer: key(21).public_key(),
            pool: hash(22),
            instance: token(6),
        },
        request: token(23),
        revision: 3,
        mode: Kind::Intake,
        grant: grant::assigned().2.body.reference(),
        attempt: 1,
        reservation: hash(18),
    }
}

pub(super) fn sign(b: &Barrier, stage: Stage) -> Proof {
    let report = Cessation {
        barrier: b.digest().unwrap(),
        local_barrier: 1,
        stage,
        exit: if matches!(stage, Stage::Idle | Stage::Exited | Stage::Returned) {
            hash(24)
        } else {
            String::new()
        },
        handback: if stage == Stage::Returned {
            hash(25)
        } else {
            String::new()
        },
        observed: START + 50_000,
    }
    .sign(&key(3))
    .unwrap();
    let seal = Attestation {
        cessation: report.body.reference(),
        issued: START + 50_001,
    }
    .sign(&key(21))
    .unwrap();
    Proof { report, seal }
}

#[test]
fn stop_proofs_require_both_keys_and_the_exact_barrier() {
    let b = bound();
    let proof = sign(&b, Stage::Returned);
    let v: Value = serde_json::from_str(include_str!("barrier.json")).unwrap();
    assert_eq!(v["barrier"]["reference"], b.digest().unwrap());
    check(&v, "cessation", &proof.report, 3);
    check(&v, "attestation", &proof.seal, 21);
    let checked = |p: &Proof, b: &Barrier| p.stage(b, 1, 4, START + 49_999, START + 50_001);
    assert_eq!(checked(&proof, &b), Some(Stage::Returned));
    let at = START + 50_001;
    assert!(proof.pending_return(&b, 1, at - 1, at));
    assert!(proof.stage(&b, 1, b.revision - 1, at - 1, at).is_none());
    assert!(!proof.pending_return(&b, 2, START, at));
    assert!(!proof.pending_return(&b, 1, at, at));
    assert!(!proof.pending_return(&b, 1, START, at - 1));
    let mut changed = proof.clone();
    changed.seal.body.issued += 1;
    assert!(!changed.pending_return(&b, 1, START, at + 1));
    for other in [
        Stage::Idle,
        Stage::Uncertain,
        Stage::Interrupting,
        Stage::Exited,
    ] {
        assert!(!sign(&b, other).pending_return(&b, 1, START, at));
    }
    for n in [1, 2, 9, 21] {
        let mut p = proof.clone();
        p.report = p.report.body.sign(&key(n)).unwrap();
        assert_eq!(checked(&p, &b), None);
    }
    for n in [1, 2, 3, 9] {
        let mut p = proof.clone();
        p.seal = p.seal.body.sign(&key(n)).unwrap();
        assert_eq!(checked(&p, &b), None);
    }
    let changed = |f: fn(&mut Barrier)| {
        let mut other = b.clone();
        f(&mut other);
        assert_eq!(checked(&proof, &other), None);
    };
    changed(|x| x.host.device.target.generation += 1);
    changed(|x| x.host.device.pairing = hash(26));
    changed(|x| x.host.pool = hash(31));
    changed(|x| x.host.instance = token(26));
    changed(|x| x.request = token(27));
    changed(|x| x.revision = 4);
    changed(|x| x.mode = Kind::Emergency);
    changed(|x| x.grant = hash(32));
    changed(|x| x.attempt += 1);
    changed(|x| x.reservation = hash(33));
    let mut other = sign(&b, Stage::Exited);
    other.seal = proof.seal;
    assert_eq!(checked(&other, &b), None);
}

#[test]
fn no_backdating_or_idle_substitution() {
    let b = bound();
    let p = sign(&b, Stage::Exited);
    let now = START + 50_001;
    assert_eq!(p.stage(&b, 1, 3, now - 1, now), Some(Stage::Exited));
    assert!(p.stage(&b, 1, 2, START, now).is_none());
    assert!(p.stage(&b, 2, 3, START, now).is_none());
    assert!(p.stage(&b, 1, 3, now, now).is_none());
    assert!(p.stage(&b, 1, 3, START, now - 1).is_none());
    let mut idle = b.clone();
    idle.grant.clear();
    idle.attempt = 0;
    idle.reservation.clear();
    let checked = |b: &Barrier, stage| sign(b, stage).stage(b, 1, 3, START, now);
    assert_eq!(checked(&idle, Stage::Idle), Some(Stage::Idle));
    assert_eq!(checked(&idle, Stage::Returned), None);
    assert_eq!(checked(&idle, Stage::Exited), None);
    assert_eq!(checked(&b, Stage::Idle), None);
    for n in [1, 2, 3] {
        idle.host.enforcer = key(n).public_key();
        assert!(idle.digest().is_none());
    }
}
