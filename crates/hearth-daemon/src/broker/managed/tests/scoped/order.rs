use super::screen::{Rig, install};
use super::*;

#[test]
fn a_new_owner_permission_fences_the_bid_without_releasing_the_slot() {
    let l = Lab::new();
    let w = participant(&l, 41);
    let h = install(&l, &w, 41, 1);
    let s = locks::prepare(&l, &[w], 9);
    let r = Rig::new(&l, &l, None, &s, &h, 41, 1);
    let b = &l.broker;
    let local = || r.local();
    let x = r.offer(&local);
    b.reserve_scoped(b, &x).unwrap();
    let update = |revision| {
        let (mut p, o) = consent::permission(&h, 1, revision);
        let now = Utc::now().timestamp_millis();
        p.begins = now;
        p.ends = now + 300_000;
        let mut offer = o.body;
        offer.policy = p.digest().unwrap();
        offer.issued = p.begins;
        offer.expires = p.ends;
        let doc = offer.sign(&key(101)).unwrap();
        b.record_permission(&p, &doc)
    };
    assert!(update(1).is_err());
    assert!(update(2).unwrap());
    assert!(b.reserve_scoped(b, &x).is_err());
    b.transact(|db| {
        assert_eq!(store::active_leases_of(db, &h.owner.member)?, 1);
        Ok(())
    })
    .unwrap();
}
