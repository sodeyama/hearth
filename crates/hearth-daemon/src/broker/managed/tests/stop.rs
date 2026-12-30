mod floors;
mod replacement;
mod rollback;
use super::dispatch::{pool, request};
use super::*;
use hearth_client::{
    device::{Command, OwnerRequest, Response, Scope},
    document::Signed,
    managed::{Barrier, Ending, StopStamp},
};

pub(super) fn stop(l: &Lab, n: u8, at: i64) -> Vec<Device> {
    let response = control(
        l,
        Command::Stop {
            request_id: id(n),
            scope: Scope::All,
        },
        at,
    );
    let Response::Stop { targets, .. } = response else {
        panic!()
    };
    targets
}

fn control(l: &Lab, command: Command, at: i64) -> Response {
    let body = OwnerRequest {
        version: 1,
        broker_key: l.owner.guild.key.clone(),
        command,
    };
    let proof = crate::SignedRequest {
        signed_at: instant(at),
        sha256: hearth_client::auth::sha256_hex(&serde_json::to_vec(&(at, &body)).unwrap()),
    };
    let response = l
        .broker
        .owner_control(&l.owner.member, &proof, &body, instant(at))
        .unwrap();
    response.data
}

pub(super) type Stored = (Signed<StopStamp>, Vec<(Barrier, u32)>);

pub(super) fn stored(l: &Lab, n: u8) -> Option<Stored> {
    let row = l
        .broker
        .transact(|db| {
            Ok(db
                .query_row(
                    "SELECT stamp,targets FROM managed_stop_sets WHERE owner=?1 AND request=?2",
                    params![l.owner.member, id(n)],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?)
        })
        .unwrap()?;
    Some((
        serde_json::from_slice(&row.0).unwrap(),
        serde_json::from_slice(&row.1).unwrap(),
    ))
}

#[test]
fn the_first_stop_pins_a_grant_and_its_idle_neighbor_across_a_return_and_a_retry() {
    let l = Lab::new();
    let (plan, p) = pool(&l, 2, 8);
    let b = &l.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let first = request(&p[0], 1, 1);
    let d = b.poll_at(&first, || BASE + 200).unwrap();
    let g = &d.award.as_ref().unwrap().grant.body;
    let devices = stop(&l, 76, BASE + 211);
    let (stamp, pins) = stored(&l, 76).unwrap();
    assert_eq!(pins.len(), 2);
    assert_eq!(pins[0].0.grant, g.reference());
    assert_eq!(pins[0].0.attempt, g.attempt);
    assert_eq!(pins[0].0.reservation, g.reservation);
    assert_eq!(pins[0].1, p[0].local_barrier);
    assert_eq!(pins[1].0.attempt, 0);
    assert_eq!(stamp.body.stopped_ms, BASE + 211);
    let set = stamp
        .open_set(&l.owner, &id(76), 1, &pins, &devices, BASE + 212)
        .unwrap();
    assert_eq!(set.counts().execution_confirmed, 0);
    assert!(
        b.current_at(&plan, &p[0], &first, &d, || BASE + 213)
            .is_err()
    );
    let (seal, surrender) = retire::interrupted(&d, 1, Ending::Interrupted);
    b.reconcile_at(&seal, Some(&surrender), || BASE + 230)
        .unwrap();
    assert_eq!(stop(&l, 76, BASE + 240), devices);
    assert_eq!(stored(&l, 76).unwrap(), (stamp, pins));
    stop(&l, 77, BASE + 241);
    assert!(
        stored(&l, 77)
            .unwrap()
            .1
            .iter()
            .all(|(b, _)| b.attempt == 0)
    );
}

#[test]
fn uncertain_enrollment_and_missing_snapshot_storage_never_block_intake_or_allow_backfill() {
    let l = Lab::new();
    let _ = pool(&l, 1, 4);
    let (pin, enrollment) = l.install(2);
    let first = stop(&l, 91, BASE + 215);
    assert_eq!(first.len(), 2);
    assert!(first.iter().all(|d| d.stop_revision == 1));
    assert!(stored(&l, 91).is_none());
    assert!(
        l.broker
            .enroll_execution_at(&pin, &enrollment, || BASE + 219)
            .is_err()
    );
    assert_eq!(stop(&l, 91, BASE + 219), first);
    assert_eq!(first[1].target, pin.device.target);
    assert_eq!(first[1].closed_through, 0);
    super::cessation::acknowledge(&l, 2);
    let mut acknowledged = first;
    acknowledged[1].closed_through = 1;
    l.broker
        .enroll_execution_at(&pin, &enrollment, || BASE + 220)
        .unwrap();
    assert_eq!(stop(&l, 91, BASE + 230), acknowledged);
    assert!(stored(&l, 91).is_none());
    l.broker
        .transact(|db| {
            db.execute_batch(
                "CREATE TRIGGER no_snapshot BEFORE INSERT ON managed_stop_sets
            BEGIN SELECT RAISE(ABORT,'storage unavailable'); END;",
            )?;
            Ok(())
        })
        .unwrap();
    assert!(
        stop(&l, 92, BASE + 240)
            .iter()
            .all(|d| d.stop_revision == 2)
    );
    assert!(stored(&l, 92).is_none());
    l.broker
        .transact(|db| {
            db.execute_batch("DROP TRIGGER no_snapshot;")?;
            Ok(())
        })
        .unwrap();
    stop(&l, 92, BASE + 241);
    assert!(stored(&l, 92).is_none());
    stop(&l, 93, BASE + 242);
    assert_eq!(stored(&l, 93).unwrap().1.len(), 2);
}
