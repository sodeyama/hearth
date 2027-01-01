use super::super::cessation::{acknowledge, proof};
use super::*;
use hearth_client::managed::Stage;

#[test]
fn an_acknowledgement_from_after_the_read_time_cannot_advance_either_view() {
    use hearth_client::managed::Counts;
    for legacy in [false, true] {
        let l = Lab::new();
        if legacy {
            let _ = l.install(1);
        } else {
            let _ = pool(&l, 1, 8);
        }
        let b = &l.broker;
        let at = BASE + 10_000;
        let devices = stop(&l, 91, at);
        let closed_at = BASE + 15_000;
        let read = |now| {
            b.transact(|db| crate::broker::managed::stop::log::totals(db, &l.owner, &id(91), now))
        };
        assert_eq!(read(at).unwrap().1, Counts::control_only(0, 1).unwrap());
        b.transact(|db| {
            assert!(store::reports::update(
                db,
                &devices[0].target,
                1,
                1,
                closed_at / 1000,
                &hash(33)
            )?);
            Ok(())
        })
        .unwrap();
        assert!(read(closed_at - 1).is_err());
        assert_eq!(
            read(closed_at).unwrap().1,
            Counts::control_only(1, 1).unwrap()
        );
        if !legacy {
            let pin = &stored(&l, 91).unwrap().1[0].0;
            let p = proof(pin, 1, Stage::Idle, at + 1, &hash(43), "");
            assert!(
                b.record_stop_at(&pin.host, &id(91), &p, || closed_at - 1)
                    .is_err()
            );
            assert!(
                b.record_stop_at(&pin.host, &id(91), &p, || closed_at)
                    .unwrap()
            );
        }
    }
}

#[test]
fn a_version_42_intake_ack_survives_migration_but_is_invisible_before_acceptance() {
    use hearth_client::managed::Counts;
    let l = Lab::new();
    let _ = l.install(1);
    let b = &l.broker;
    b.transact(|db| {
        db.execute_batch(
            "DROP TRIGGER managed_require_window;
        DROP TABLE managed_audit_windows;
        ALTER TABLE controller_audience DROP COLUMN owner_attempt_limit;
        DROP TABLE trial_polls;
        DROP TABLE trial_admissions;
        DROP TABLE scoped_waits;
        DROP INDEX managed_attempt_by_execution;
        DROP INDEX scoped_history_by_execution;
        DROP TABLE managed_stop_proofs;
        DROP TABLE managed_stop_sets;
        PRAGMA user_version=42;",
        )?;
        Ok(())
    })
    .unwrap();
    let at = BASE + 10_000;
    let targets = stop(&l, 95, at);
    assert_eq!(targets.len(), 1);
    acknowledge(&l, 1);
    let restart = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let read = |now| {
        restart.transact(|db| crate::broker::managed::stop::log::totals(db, &l.owner, &id(95), now))
    };
    assert!(read(at - 1).is_err());
    let expected = (1, Counts::control_only(1, 1).unwrap());
    assert_eq!(read(at).unwrap(), expected);
    assert_eq!(
        restart.managed_stop_counts(&l.owner, &id(95)).unwrap(),
        expected
    );
    assert!(stored(&l, 95).is_none());
}

#[test]
fn revocation_while_the_clock_is_behind_keeps_the_original_stop_and_its_evidence_readable() {
    for recorded in [false, true] {
        let l = Lab::new();
        let _ = pool(&l, 1, 8);
        let b = &l.broker;
        stop(&l, 93, BASE + 10_000);
        acknowledge(&l, 1);
        let pin = &stored(&l, 93).unwrap().1[0].0;
        let idle = proof(pin, 1, Stage::Idle, BASE + 19_998, &hash(12), "");
        if recorded {
            assert!(
                b.record_stop_at(&pin.host, &id(93), &idle, || BASE + 20_000)
                    .unwrap()
            );
        }
        let response = control(
            &l,
            Command::Revoke {
                target: pin.host.device.target.clone(),
            },
            BASE + if recorded { 15_000 } else { 5_000 },
        );
        let Response::Registration { device } = response else {
            panic!()
        };
        let expected = BASE / 1000 + if recorded { 20 } else { 10 };
        assert_eq!(device.revoked_at, Some(expected));
        let restart = Broker::open(b.config.clone())
            .unwrap()
            .with_device_control()
            .unwrap();
        let (_, counts) = restart.managed_stop_counts(&l.owner, &id(93)).unwrap();
        assert_eq!(
            (counts.intake_closed, counts.idle),
            (1, usize::from(recorded))
        );
        let retry = restart.record_stop_at(&pin.host, &id(93), &idle, || BASE + 21_000);
        if recorded {
            assert!(!retry.unwrap());
        } else {
            assert!(retry.is_err());
        }
        assert!(restart.managed_stop_barrier(&pin.host, &id(93)).is_err());
    }
}
