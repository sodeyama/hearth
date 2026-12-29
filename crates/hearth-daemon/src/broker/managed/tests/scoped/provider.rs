use super::screen::{Rig, install};
use super::*;
use std::cell::Cell;

#[test]
fn a_bid_survives_retries_and_occupies_the_pool_until_a_verified_return() {
    let l = Lab::new();
    let w = participant(&l, 41);
    let h = install(&l, &w, 41, 1);
    let s = locks::prepare(&l, &[w], 9);
    let mut r = Rig::new(&l, &l, None, &s, &h, 41, 1);
    let b = &l.broker;
    let reads = Cell::new(false);
    let local = || r.local();
    let x = r.offer(&local);
    let late = || if reads.replace(true) { None } else { r.local() };
    assert!(b.reserve_scoped(b, &r.offer(&late)).is_err());
    assert!(b.ready_scoped(b, &x));
    let bid = b.reserve_scoped(b, &x).unwrap();
    assert_eq!(bid, b.reserve_scoped(b, &x).unwrap());
    assert!(!b.ready_scoped(b, &x));
    let next = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert_eq!(bid, next.reserve_scoped(&next, &x).unwrap());
    assert!(next.poll_managed(&r.p.request).is_err());
    let public = serde_json::to_string(&bid).unwrap();
    for private in [
        &h.pool,
        &h.device.target.id,
        &h.device.pairing,
        &h.instance,
        &h.enforcer,
        &h.device.execution,
        &r.p.request.hold.body.reservation,
    ] {
        assert!(!public.contains(private));
    }
    r.p = Rig::evidence(&r.route, &h, 41, 1, 2, Utc::now().timestamp_millis());
    r.machine = r.p.machine.body.reference();
    assert!(!next.ready_scoped(&next, &r.offer(&|| r.local())));
    assert!(next.reserve_scoped(&next, &r.offer(&|| r.local())).is_err());
    next.transact(|db| {
        assert_eq!(store::active_leases_of(db, &h.owner.member)?, 1);
        let count: i64 = db.query_row("SELECT COUNT(*) FROM managed_fences", [], |r| r.get(0))?;
        assert_eq!(count, 1);
        Ok(())
    })
    .unwrap();
}
