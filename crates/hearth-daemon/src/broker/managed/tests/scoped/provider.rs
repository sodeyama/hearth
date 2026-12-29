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

#[test]
fn an_unanswered_bid_can_be_identified_and_returned_after_withdrawal_and_restart() {
    let l = Lab::new();
    let w = participant(&l, 41);
    let h = install(&l, &w, 41, 1);
    let s = locks::prepare(&l, &[w], 5);
    let r = Rig::new(&l, &l, None, &s, &h, 41, 1);
    let b = &l.broker;
    let local = || r.local();
    let x = r.offer(&local);
    assert!(b.recover_scoped_bid(&h, &r.p).is_err());
    let lost = b.reserve_scoped(b, &x).unwrap();
    let stop = Close {
        job: r.job.clone(),
        stage: s.stage.body.reference(),
        request: id(17),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(2))
    .unwrap();
    assert!(b.close_scoped(&l.owner, &stop).unwrap());
    b.transact(|db| {
        db.execute(
            "UPDATE owner_devices SET last_seen_s=?1",
            [Utc::now().timestamp() - 46],
        )?;
        Ok(())
    })
    .unwrap();
    let next = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert!(next.reserve_scoped(&next, &x).is_err());
    let mut wrong = r.p.clone();
    wrong.request.poll = wrong.request.poll.body.sign(&key(102)).unwrap();
    assert!(next.recover_scoped_bid(&h, &wrong).is_err());
    let mut wrong = h.clone();
    wrong.instance = id(18);
    assert!(next.recover_scoped_bid(&wrong, &r.p).is_err());
    let recovered = next.recover_scoped_bid(&h, &r.p).unwrap();
    assert_eq!(recovered, lost);
    assert!(next.choose_scoped(&next, &x, &recovered).is_err());
    let proof = super::release::proof(&r, &recovered, 1);
    let done = next
        .release_scoped(&next, &r.job, &r.route, &recovered, &proof)
        .unwrap();
    assert!(done.body.choice.is_empty());
    assert_eq!(next.recover_scoped_bid(&h, &r.p).unwrap(), recovered);
    next.transact(|db| {
        assert_eq!(store::active_leases_of(db, &h.owner.member)?, 0);
        Ok(())
    })
    .unwrap();
}

#[test]
#[ignore = "waits for an actual scoped bid to expire"]
fn recover_a_lost_response_after_the_bid_deadline_and_return_without_a_choice() {
    let l = Lab::new();
    let w = participant(&l, 41);
    let h = install(&l, &w, 41, 1);
    let file = locks::prepare(&l, &[w], 7);
    let r = Rig::new(&l, &l, None, &file, &h, 41, 1);
    let local = || r.local();
    let x = r.offer(&local);
    let b = &l.broker;
    let lost = b.reserve_scoped(b, &x).unwrap();
    let ms = lost.body.expires - Utc::now().timestamp_millis();
    assert!((1..=45_000).contains(&ms));
    std::thread::sleep(std::time::Duration::from_millis(ms as u64 + 20));
    assert!(Utc::now().timestamp_millis() >= lost.body.expires);
    let next = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert!(next.reserve_scoped(&next, &x).is_err());
    let original = next.recover_scoped_bid(&h, &r.p).unwrap();
    assert_eq!(original, lost);
    assert!(next.choose_scoped(&next, &x, &original).is_err());
    let proof = super::release::proof(&r, &original, 1);
    let count = || {
        next.transact(|db| Ok(store::active_leases_of(db, &h.owner.member)?))
            .unwrap()
    };
    assert_eq!(count(), 1);
    let receipt = next
        .release_scoped(&next, &r.job, &r.route, &original, &proof)
        .unwrap();
    assert!(receipt.body.choice.is_empty());
    assert_eq!(
        receipt,
        next.release_scoped(&next, &r.job, &r.route, &original, &proof)
            .unwrap()
    );
    assert_eq!(count(), 0);
    eprintln!("waited for expiry ({ms} ms remaining), recovered the original bid, holds 1 to 0");
}
