use super::super::cessation::{acknowledge, proof};
use super::*;
use hearth_client::managed::{Counts, Stage};

fn replace(l: &Lab) -> Host {
    let p = Pairing::issue(
        &l.owner.member,
        &l.owner.guild.key,
        Target {
            id: id(1),
            generation: 2,
        },
        &id(110),
        &key(111),
        BASE / 1000 - 1,
    )
    .unwrap();
    control(
        l,
        Command::Confirm {
            pairing: Box::new(p.clone()),
        },
        BASE + 241,
    );
    l.broker
        .transact(|db| {
            assert_eq!(
                db.execute(
                    "UPDATE owner_devices SET last_seen_s=?1 WHERE id=?2 AND generation=?3",
                    params![BASE / 1000, p.target.id, p.target.generation]
                )?,
                1
            );
            Ok(())
        })
        .unwrap();
    let host = Host {
        owner: l.owner.clone(),
        device: hearth_client::managed::Device {
            target: p.target.clone(),
            pairing: p.fingerprint(),
            execution: key(13).public_key(),
        },
        enforcer: key(60).public_key(),
        pool: hash(114),
        instance: id(115),
    };
    let binding = Binding {
        host: host.clone(),
        control: p.device_key.clone(),
        id: id(116),
        issued: BASE + 242,
        expires: BASE + 900_000,
    }
    .sign(&key(13))
    .unwrap();
    let approval = Enrollment {
        binding: binding.body.reference(),
        issued: BASE + 243,
    }
    .sign(&key(2))
    .unwrap();
    assert!(
        l.broker
            .enroll_execution_at(
                &host,
                &Registration {
                    pairing: p,
                    binding,
                    approval
                },
                || BASE + 244
            )
            .unwrap()
    );
    host
}

fn stop_one(l: &Lab, n: u8, host: &Host, at: i64) {
    let response = control(
        l,
        Command::Stop {
            request_id: id(n),
            scope: Scope::One {
                target: host.device.target.clone(),
            },
        },
        at,
    );
    let Response::Stop { targets, .. } = response else {
        panic!()
    };
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].target, host.device.target);
}

#[test]
fn outstanding_work_survives_replacement_of_both_pool_and_execution_key() {
    for unresolved in [false, true] {
        let l = Lab::new();
        let (plan, p) = pool(&l, 2, 8);
        let b = &l.broker;
        b.enqueue_at(&plan, || BASE + 160).unwrap();
        let d = b.poll_at(&request(&p[0], 1, 1), || BASE + 200).unwrap();
        assert!(d.award.is_some());
        if !unresolved {
            let (seal, surrender) = retire::interrupted(&d, 1, Ending::Interrupted);
            b.reconcile_at(&seal, Some(&surrender), || BASE + 230)
                .unwrap();
        }
        control(
            &l,
            Command::Revoke {
                target: p[0].host.device.target.clone(),
            },
            BASE + 231,
        );
        assert_eq!(stop(&l, 74, BASE + 232).len(), 1);
        stop_one(&l, 75, &p[1].host, BASE + 233);
        assert!(stored(&l, 75).is_some());
        let host = replace(&l);
        stop_one(&l, 76, &host, BASE + 245);
        let targets = stop(&l, 77, BASE + 250);
        assert_eq!(targets.len(), 2);
        acknowledge(&l, 1);
        acknowledge(&l, 2);
        let pin = Barrier {
            host,
            request: id(77),
            revision: targets[0].stop_revision,
            mode: hearth_client::managed::Kind::Intake,
            grant: String::new(),
            attempt: 0,
            reservation: String::new(),
        };
        let idle = proof(&pin, 10, Stage::Idle, BASE + 251, &hash(117), "");
        assert_eq!(
            b.record_stop_at(&pin.host, &id(77), &idle, || BASE + 253)
                .is_err(),
            unresolved
        );
        assert_eq!(stored(&l, 77).is_none(), unresolved);
        assert_eq!(stored(&l, 74).is_none(), unresolved);
        assert_eq!(stored(&l, 76).is_none(), unresolved);
        let counts = b.managed_stop_counts(&l.owner, &id(77)).unwrap().1;
        if unresolved {
            assert_eq!(counts, Counts::control_only(2, 2).unwrap());
        } else {
            assert_eq!((counts.idle, counts.execution_confirmed), (1, 1));
        }
    }
}

#[test]
fn an_old_generation_cannot_approve_its_successor_or_acquire_a_new_slot() {
    use super::super::trial::{counts, intent};
    for was_admitted in [false, true] {
        let l = Lab::new();
        let (plan, p) = pool(&l, 1, 16);
        let b = &l.broker;
        let doc = intent(&l, &plan, 71);
        let original = was_admitted.then(|| b.admit_trial_at(&doc, || BASE + 180).unwrap());
        control(
            &l,
            Command::Revoke {
                target: p[0].host.device.target.clone(),
            },
            BASE + 231,
        );
        let next = replace(&l);
        assert_eq!(next.device.target.id, p[0].host.device.target.id);
        assert_ne!(next.device.execution, p[0].host.device.execution);
        let result = b.admit_trial_at(&doc, || BASE + 247).unwrap();
        if let Some(r) = original {
            assert_eq!(result, r);
        }
        assert_eq!(result.body.admitted, was_admitted);
        assert!(result.matches(&doc));
        let saved = b
            .lookup_trial_at(&doc.inquire(&key(2), id(91), BASE + 249).unwrap(), || {
                BASE + 250
            })
            .unwrap();
        assert_eq!(saved.body.receipt, Some(result));
        let previous = request(&p[0], 1, 1);
        if let Ok(reply) = b.poll_at(&previous, || BASE + 251) {
            assert!(reply.award.is_none());
        }
        let stale_attempt = intent(&l, &plan, 72);
        let refused = b.admit_trial_at(&stale_attempt, || BASE + 252).unwrap();
        assert!(!refused.body.admitted);
        let n = u32::from(was_admitted);
        assert_eq!(counts(b), (2, n, n, n * plan.verified().unwrap().shards()));
        b.transact(|db| {
            assert_eq!(store::active_leases_of(db, &l.owner.member)?, 0);
            Ok(())
        })
        .unwrap();
    }
}
