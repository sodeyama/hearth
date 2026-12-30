use super::super::cessation::{acknowledge, proof};
use super::*;
use hearth_client::managed::{Attestation, Proof, Stage};

fn idle(pin: &Barrier, n: u8, floor: u32, at: i64) -> Proof {
    let mut body = proof(pin, n, Stage::Idle, at, &hash(11), "").report.body;
    body.local_barrier = floor;
    let report = body.sign(&key(n + 3)).unwrap();
    let seal = Attestation {
        cessation: report.body.reference(),
        issued: at + 1,
    }
    .sign(&key(n + 50))
    .unwrap();
    Proof { report, seal }
}

#[test]
fn every_new_stop_inherits_each_targets_highest_already_received_barrier() {
    let l = Lab::new();
    let _ = pool(&l, 2, 8);
    let b = &l.broker;
    for n in [71, 72] {
        stop(&l, n, BASE + 210 + i64::from(n));
    }
    acknowledge(&l, 1);
    acknowledge(&l, 2);
    let send = |n: u8, device: u8, floor, at| {
        let pin = &stored(&l, n).unwrap().1[usize::from(device - 1)].0;
        let p = idle(pin, device, floor, BASE + at);
        b.record_stop_at(&pin.host, &id(n), &p, || BASE + at + 2)
    };
    assert!(send(72, 1, 7, 285).unwrap());
    assert!(send(71, 1, 2, 286).unwrap());
    assert!(send(71, 2, 4, 286).unwrap());
    stop(&l, 73, BASE + 289);
    let pins = stored(&l, 73).unwrap().1;
    assert_eq!((pins[0].1, pins[1].1), (7, 4));
    acknowledge(&l, 1);
    acknowledge(&l, 2);
    assert!(send(73, 1, 1, 291).is_err());
    assert!(send(73, 2, 3, 292).is_err());
    assert!(send(73, 1, 7, 293).unwrap());
    assert!(send(73, 2, 5, 294).unwrap());
    stop(&l, 74, BASE + 297);
    let pins = stored(&l, 74).unwrap().1;
    assert_eq!((pins[0].1, pins[1].1), (7, 5));
    assert_eq!(b.managed_stop_counts(&l.owner, &id(73)).unwrap().1.idle, 2);
}

#[test]
fn future_or_unreadable_history_still_stops_intake_without_a_new_execution_snapshot() {
    let l = Lab::new();
    let _ = pool(&l, 1, 8);
    let b = &l.broker;
    stop(&l, 71, BASE + 210);
    acknowledge(&l, 1);
    let pin = &stored(&l, 71).unwrap().1[0].0;
    let proof = idle(pin, 1, 8, BASE + 211);
    assert!(
        b.record_stop_at(&pin.host, &id(71), &proof, || BASE + 215)
            .unwrap()
    );
    assert_eq!(stop(&l, 72, BASE + 214)[0].stop_revision, 2);
    assert!(stored(&l, 72).is_none());
    stop(&l, 73, BASE + 215);
    assert_eq!(stored(&l, 73).unwrap().1[0].1, 8);
    b.transact(|db| {
        db.execute(
            "UPDATE managed_stop_proofs SET evidence=x'7b7d' WHERE request=?1",
            [id(71)],
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(stop(&l, 74, BASE + 217)[0].stop_revision, 4);
    assert!(stored(&l, 74).is_none());
}
