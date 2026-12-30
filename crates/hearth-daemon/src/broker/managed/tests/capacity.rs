use super::dispatch::{pool, request};
use super::*;
use Constraint::*;
use hearth_client::managed::{Policy, view::*};
use hearth_core::WorkloadPrimitive;

fn selection(p: &[Policy]) -> CapacityQuery {
    CapacityQuery {
        owner: p[0].host.owner.clone(),
        devices: p.iter().map(|v| v.host.device.clone()).collect(),
        primitive: p[0].primitive,
        model: p[0].model.clone(),
        runtimes: vec![p[0].runtime.clone()],
        memory_gib: p[0].memory_gib,
    }
}

fn observe(l: &Lab, q: &CapacityQuery, now: i64) -> Result<Vec<Constraint>> {
    let ask = Inspect::Capacity {
        query: Box::new(q.clone()),
    };
    let b = &l.broker;
    let response = b.transact(|db| b.observe_managed(db, &l.owner, &ask, now))?;
    assert!(response.answers(&l.owner, &ask));
    assert!(response.recent_capacity(now + 44_999));
    assert!(!response.recent_capacity(now + 45_000));
    assert!(!response.recent_capacity(now - 1));
    assert!(!response.answers(&l.owner, &Inspect::Inventory));
    let Readout::Capacity { report } = response.data else {
        panic!()
    };
    Ok(report.rows.into_iter().map(|r| r.reason).collect())
}

#[test]
fn preflight_cannot_register_a_device_acquire_a_slot_or_follow_a_replacement() {
    let l = Lab::new();
    let b = &l.broker;
    let (plan, p) = pool(&l, 2, 16);
    let q = selection(&p);
    let read = |q: &CapacityQuery| observe(&l, q, BASE + 170);
    let mut none = q.clone();
    none.devices.clear();
    assert!(read(&none).unwrap().is_empty());
    let available = || {
        b.transact(|db| Ok(store::active_leases_of(db, &l.owner.member)?))
            .unwrap()
    };
    assert_eq!(available(), 0);
    for _ in 0..2 {
        assert_eq!(read(&q).unwrap(), [ReservationUnverified; 2]);
    }
    for change in 0..6 {
        let mut other = q.clone();
        match change {
            0 => other.devices.reverse(),
            1 => other.devices[0].target.generation += 1,
            2 => other.devices[0].pairing = hash(94),
            3 => other.devices[0].execution = key(95).public_key(),
            4 => other.owner.key = key(96).public_key(),
            _ => other.devices[1].target.id = id(99),
        }
        assert!(read(&other).is_err());
    }
    assert_eq!(available(), 0);
    b.enqueue_at(&plan, || BASE + 180).unwrap();
    let r = request(&p[0], 1, 1);
    assert!(b.poll_at(&r, || BASE + 200).unwrap().award.is_some());
    assert_eq!(available(), 1);
    let busy = observe(&l, &q, BASE + 210).unwrap();
    assert_eq!(busy[0], PoolBusy);
    assert_eq!(available(), 1);
    b.withdraw_permission_at(&p[0].host, &r.poll.body.offer, || BASE + 220)
        .unwrap();
    assert_eq!(observe(&l, &q, BASE + 230).unwrap()[0], Withdrawn);
    b.transact(|db| {
        store::devices::revoke(db, &l.owner.member, &q.devices[0].target, BASE / 1000)?;
        Ok(())
    })
    .unwrap();
    assert!(observe(&l, &q, BASE + 240).is_err());
    assert_eq!(
        observe(&l, &selection(&p[1..]), BASE + 240).unwrap().len(),
        1
    );
}

#[test]
fn classify_incompatible_unconfirmed_closed_stale_and_expired_independently() {
    let l = Lab::new();
    let (_, p) = pool(&l, 1, 16);
    let b = &l.broker;
    let q = selection(&p);
    let check =
        |q: &CapacityQuery, reason| assert_eq!(observe(&l, q, BASE + 150).unwrap(), [reason]);
    check(&q, ReservationUnverified);
    check(
        &CapacityQuery {
            memory_gib: q.memory_gib + 1,
            ..q.clone()
        },
        InsufficientMemory,
    );
    check(
        &CapacityQuery {
            primitive: WorkloadPrimitive::RlRollout,
            ..q.clone()
        },
        IncompatibleWork,
    );
    check(
        &CapacityQuery {
            model: hash(222),
            ..q.clone()
        },
        DifferentModel,
    );
    check(
        &CapacityQuery {
            runtimes: vec![format!("hearth/vllm@sha256:{}", hash(32))],
            ..q.clone()
        },
        UnsupportedRuntime,
    );
    assert!(observe(&l, &q, BASE + 99).is_err());
    assert_eq!(observe(&l, &q, BASE + 800_000).unwrap(), [Stale]);
    assert_eq!(observe(&l, &q, BASE + 900_000).unwrap(), [Expired]);
    let (h, reg) = l.install(2);
    b.enroll_execution_at(&h, &reg, || BASE + 3).unwrap();
    check(
        &CapacityQuery {
            devices: vec![h.device],
            ..q.clone()
        },
        NoConsent,
    );
    b.transact(|db| {
        db.execute("UPDATE owner_devices SET stop_revision=1", [])?;
        Ok(())
    })
    .unwrap();
    check(&q, StopRequested);
    b.transact(|db| {
        db.execute("UPDATE owner_devices SET closed_through=1", [])?;
        Ok(())
    })
    .unwrap();
    check(&q, IntakeClosed);
}

#[test]
#[ignore = "manual preflight timing with ten thousand open shards"]
fn measure_preflight_with_ten_thousand_open_shards() {
    let l = Lab::new();
    let (plan, p) = pool(&l, 2, 40_000);
    let b = &l.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let q = selection(&p);
    let count: u32 = b
        .transact(|db| {
            Ok(db.query_row(
                "SELECT COUNT(*) FROM managed_slots WHERE state='open'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(count, 10_000);
    let start = std::time::Instant::now();
    for n in 0..10 {
        assert_eq!(
            observe(&l, &q, BASE + 170 + n).unwrap(),
            [ReservationUnverified; 2]
        );
    }
    eprintln!("10 reads over {count} open shards in {:?}", start.elapsed());
}

#[test]
fn closing_intake_does_not_confirm_exit_or_release_a_running_reservation() {
    let l = Lab::new();
    let (plan, p) = pool(&l, 1, 16);
    let q = selection(&p);
    let b = &l.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, _) = super::receipt::valid(&plan, &p[0], &r, &d);
    b.start_at(&proof.start(), || BASE + 220).unwrap();
    assert_eq!(observe(&l, &q, BASE + 221).unwrap(), [PoolBusy]);
    assert_eq!(super::stop::stop(&l, 76, BASE + 222).len(), 1);
    assert_eq!(observe(&l, &q, BASE + 223).unwrap(), [StopRequested]);
    let (_, waiting) = b.managed_stop_counts(&l.owner, &id(76)).unwrap();
    assert_eq!(
        (
            waiting.intake_closed,
            waiting.execution_confirmed,
            waiting.handback_confirmed
        ),
        (0, 0, 0)
    );
    super::cessation::acknowledge(&l, 1);
    assert_eq!(observe(&l, &q, BASE + 224).unwrap(), [IntakeClosed]);
    let (_, c) = b.managed_stop_counts(&l.owner, &id(76)).unwrap();
    assert_eq!(
        (c.intake_closed, c.execution_confirmed, c.handback_confirmed),
        (1, 0, 0)
    );
    assert_eq!(
        b.transact(|db| Ok(store::active_leases_of(db, &l.owner.member)?))
            .unwrap(),
        1
    );
}
