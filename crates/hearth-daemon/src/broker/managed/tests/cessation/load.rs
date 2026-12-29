use super::*;
use std::time::Instant;

#[test]
#[ignore = "manual stop timing with the largest device set"]
fn measure_stop_evidence_with_sixty_four_targets_and_ten_thousand_shards() {
    let l = Lab::new();
    let (plan, p) = pool(&l, 2, 40_000);
    let b = &l.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    for n in 3..=64 {
        let (pin, reg) = l.install_for(
            n,
            &l.owner,
            &key(2),
            &key(n + 63),
            &key(n + 126),
            &key(n + 189),
        );
        assert!(b.enroll_execution_at(&pin, &reg, || BASE + 165).unwrap());
    }
    let d = b.poll_at(&request(&p[0], 1, 1), || BASE + 200).unwrap();
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    let start = Instant::now();
    assert_eq!(stop(&l, 76, BASE + 211).len(), 64);
    let freeze = start.elapsed();
    let group = stored(&l, 76).unwrap().1;
    assert_eq!(group.len(), 64);
    let first = &group[0].0;
    assert_eq!(first.host.device.target.id, id(1));
    assert_eq!(first.grant, h.body.grant);
    let inspect = || b.managed_stop_counts(&l.owner, &id(76)).unwrap().1;
    let before = inspect();
    assert_eq!(before, Counts::control_only(0, 64).unwrap());
    acknowledge(&l, 1);
    let back = proof(
        first,
        1,
        Stage::Returned,
        BASE + 240,
        &h.body.exit,
        &h.body.reference(),
    );
    assert!(b.reconcile_at(&h, Some(&s), || BASE + 230).unwrap());
    assert!(
        b.record_stop_at(&first.host, &id(76), &back, || BASE + 244)
            .unwrap()
    );
    let start = Instant::now();
    for n in 3..=64 {
        let pin = &group[usize::from(n - 1)].0;
        assert_eq!(pin.host.device.target.id, id(n));
        assert!(pin.grant.is_empty());
        acknowledge(&l, n);
        let report = Cessation {
            barrier: pin.digest().unwrap(),
            local_barrier: u32::from(n),
            stage: Stage::Idle,
            exit: hash(n),
            handback: String::new(),
            observed: BASE + 250,
        }
        .sign(&key(n + 126))
        .unwrap();
        let seal = Attestation {
            cessation: report.body.reference(),
            issued: BASE + 251,
        }
        .sign(&key(n + 189))
        .unwrap();
        let evidence = Proof { report, seal };
        assert!(
            b.record_stop_at(&pin.host, &id(76), &evidence, || BASE + 252)
                .unwrap()
        );
    }
    let append = start.elapsed();
    let waiting = inspect();
    assert_eq!(
        (waiting.execution_confirmed, waiting.exit_unconfirmed),
        (63, 1)
    );
    acknowledge(&l, 2);
    assert_eq!(inspect().execution_confirmed, 63);
    let other = &group[1].0;
    let last = proof(other, 2, Stage::Idle, BASE + 253, &hash(2), "");
    assert!(
        b.record_stop_at(&other.host, &id(76), &last, || BASE + 256)
            .unwrap()
    );
    let start = Instant::now();
    let expected = Counts {
        total: 64,
        intake_closed: 64,
        execution_confirmed: 64,
        exit_unconfirmed: 0,
        interruption_pending: 0,
        idle: 63,
        handback_confirmed: 1,
    };
    for _ in 0..10 {
        assert_eq!(inspect(), expected);
    }
    let reading = start.elapsed();
    let start = Instant::now();
    assert_eq!(stop(&l, 77, BASE + 257).len(), 64);
    let repeat = start.elapsed();
    let after = stored(&l, 77).unwrap().1;
    assert_eq!(after.len(), 64);
    for (index, (new, floor)) in after.iter().enumerate() {
        assert!(new.grant.is_empty());
        let n = index as u32 + 1;
        assert_eq!(*floor, if n < 3 { 1 } else { n });
    }
    assert_eq!(inspect(), expected);
    assert_eq!(
        b.managed_stop_counts(&l.owner, &id(77)).unwrap().1,
        Counts::control_only(0, 64).unwrap()
    );
    let slots = b
        .transact(|db| {
            Ok(db.query_row("SELECT COUNT(*) FROM managed_slots", [], |r| {
                r.get::<_, u32>(0)
            })?)
        })
        .unwrap();
    assert_eq!(slots, 10000);
    eprintln!(
        "stop targets=64 slots={slots} capture={freeze:?} append_62={append:?} ten_reads={reading:?} second_capture={repeat:?}"
    );
}
