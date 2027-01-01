use super::*;
use crate::setup::{schema::Role as ProfileRole, settings::Profile};
use hearth_client::managed::{Policy, Role};
use hearth_core::WorkloadPrimitive;
use hearth_daemon::MlxRuntime;
use serde_json::json;
use ticket::{booking, host};

fn setup_conditions() -> (TempDir, Local, Profile, Policy, Reservation) {
    let (dir, mut local) = setup();
    let pin = host();
    let r = booking(&pin);
    local.authority = Some(r.pool);
    local.root = dir.path().join("active");
    local.at.error_ms = 0;
    local.observed = Some(r);
    Book::provision(&local).unwrap();
    let policy = Policy {
        host: pin.clone(),
        requester: pin.owner.clone(),
        role: Role::Generate,
        primitive: WorkloadPrimitive::EvalShard,
        runtime: MlxRuntime::reference(),
        model: hex::encode([54; 32]),
        memory_gib: 3,
        slots: 1,
        revision: 2,
        local_barrier: 0,
        stop_revision: 0,
        begins: 90_000,
        ends: 200_000,
    };
    let profile = Profile {
        roles: [ProfileRole::Worker].into(),
        settings: [
            (
                "worker.schedule".into(),
                json!([{"days":[4],"start":"00:00","end":"02:00","utc_offset_minutes":0}]),
            ),
            ("worker.daily_minutes".into(), json!(3)),
            (
                "worker.runtimes".into(),
                json!([{"runner":"mlx-lm","reference":policy.runtime}]),
            ),
            ("worker.primitives".into(), json!(["eval.shard"])),
            ("worker.vram_gb".into(), json!(4)),
            ("worker.memory_budget_mib".into(), json!(3072)),
            ("worker.load_limit".into(), json!(50)),
            ("worker.reservation".into(), json!("external")),
            ("worker.recipients".into(), json!([policy.requester.member])),
        ]
        .into(),
    };
    profile.validate().unwrap();
    (dir, local, profile, policy, r)
}

#[test]
fn a_reviewed_profile_is_specific_to_one_host_revision_and_workload() {
    let (_dir, _local, p, policy, r) = setup_conditions();
    let digest = policy.digest().unwrap();
    let s = Selection {
        pin: &policy.host,
        terms: &policy,
        digest: &digest,
        profile_revision: 7,
        access: r.pool.access,
    };
    assert!(s.fits(&p, 7, r.pool));
    assert!(!s.fits(&p, 8, r.pool));
    let mismatches = [
        ("recipients", json!(["github:bob@home.example"])),
        ("runtimes", json!([])),
        ("primitives", json!(["data.synth"])),
        ("slots", json!(2)),
        ("memory_budget_mib", json!(3071)),
        ("vram_gb", json!(2)),
        ("reservation", json!("dedicated")),
    ];
    for (key, value) in mismatches {
        let mut other = p.clone();
        other.settings.insert(format!("worker.{key}"), value);
        assert!(!s.fits(&other, 7, r.pool), "{key}");
    }
    let mut replaced = policy.host.clone();
    replaced.device.target.generation += 1;
    assert!(
        !Selection {
            pin: &replaced,
            ..s
        }
        .fits(&p, 7, r.pool)
    );
    let mut order = policy.clone();
    order.model = hex::encode([43; 32]);
    assert!(!Selection { terms: &order, ..s }.fits(&p, 7, r.pool));
    for pool in [
        POOL,
        Pool {
            access: Access::Dedicated,
            ..r.pool
        },
        Pool {
            physical: [62; 32],
            ..r.pool
        },
        Pool {
            enforcer: [59; 32],
            ..r.pool
        },
    ] {
        assert!(!s.fits(&p, 7, pool));
    }
}

#[test]
fn only_current_positive_local_observations_pass_the_screen() {
    let (_dir, local, profile, p, r) = setup_conditions();
    let mut book = Book::open(&local).unwrap();
    let digest = p.digest().unwrap();
    let selection = Selection {
        pin: &p.host,
        terms: &p,
        digest: &digest,
        profile_revision: 7,
        access: r.pool.access,
    };
    let at = local.at;
    book.approve_pool_profiles(&local, 0, 0, &[&profile], at)
        .unwrap();
    let c = Conditions {
        measured: at,
        expires_ms: 100_400,
        idle: Some(true),
        external_power: Some(true),
        thermal: Some(Thermal::Fair),
        load_percent: Some(49),
        available_mib: Some(3072),
        other_slots: Some(0),
        installed: Some(&p.runtime),
    };
    let base = WorkerCheck {
        profile: &profile,
        revision: 7,
        selection,
        at,
        conditions: c,
        active: None,
    };
    assert_eq!(book.worker_conditions_through(&base).unwrap(), 100_400);
    for conditions in [
        Conditions { idle: None, ..c },
        Conditions {
            idle: Some(false),
            ..c
        },
        Conditions {
            external_power: None,
            ..c
        },
        Conditions {
            external_power: Some(false),
            ..c
        },
        Conditions { thermal: None, ..c },
        Conditions {
            thermal: Some(Thermal::Serious),
            ..c
        },
        Conditions {
            load_percent: None,
            ..c
        },
        Conditions {
            load_percent: Some(50),
            ..c
        },
        Conditions {
            available_mib: None,
            ..c
        },
        Conditions {
            available_mib: Some(3071),
            ..c
        },
        Conditions {
            other_slots: None,
            ..c
        },
        Conditions {
            other_slots: Some(1),
            ..c
        },
        Conditions {
            installed: None,
            ..c
        },
        Conditions {
            installed: Some("other"),
            ..c
        },
        Conditions {
            expires_ms: 100_000,
            ..c
        },
        Conditions {
            expires_ms: 101_001,
            ..c
        },
        Conditions {
            measured: Sample {
                wake_generation: 2,
                ..at
            },
            ..c
        },
        Conditions {
            measured: Sample {
                monotonic_ms: 501,
                ..at
            },
            ..c
        },
    ] {
        assert!(
            book.worker_conditions_through(&WorkerCheck { conditions, ..base })
                .is_err()
        );
    }
    for key in ["worker.thermal_stop", "worker.load_limit"] {
        let mut changed = profile.clone();
        if key == "worker.thermal_stop" {
            changed.settings.insert(key.to_owned(), json!("fair"));
        } else {
            changed.settings.remove(key);
        }
        let previous = book.pool_profile_revision().unwrap();
        book.approve_pool_profiles(&local, previous, 0, &[&profile, &changed], at)
            .unwrap();
        assert!(
            book.worker_conditions_through(&WorkerCheck {
                profile: &changed,
                ..base
            })
            .is_err()
        );
    }
    let _held = book.reserve(r.holder, r, BUDGET, &local).unwrap();
    assert!(book.worker_conditions_through(&base).is_err());
    let target = book.target(&r).unwrap();
    let wrong = Target {
        attempt: Some([27; 32]),
        ..target
    };
    assert!(
        book.worker_conditions_through(&WorkerCheck {
            active: Some(&wrong),
            ..base
        })
        .is_err()
    );
    let held = WorkerCheck {
        active: Some(&target),
        ..base
    };
    assert_eq!(book.worker_conditions_through(&held).unwrap(), 100_400);
    let later = Sample {
        monotonic_ms: 900,
        unix_ms: 100_400,
        ..at
    };
    assert!(
        book.worker_conditions_through(&WorkerCheck { at: later, ..held })
            .is_err()
    );
    let fresh = Conditions {
        measured: later,
        expires_ms: 100_800,
        ..c
    };
    assert_eq!(
        book.worker_conditions_through(&WorkerCheck {
            at: later,
            conditions: fresh,
            ..held
        })
        .unwrap(),
        100_800
    );
}
