use super::dispatch::{pool, request};
use super::*;

#[test]
fn recover_the_signed_decision_even_after_withdrawal_but_reject_broken_links() {
    let lab = Lab::new();
    let (plan, p) = pool(&lab, 2, 16);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 170).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let g = &d.award.as_ref().unwrap().grant.body;
    let reference = g.reference();
    b.withdraw_permission_at(&p[0].host, &g.offer, || BASE + 210)
        .unwrap();
    let cfg = b.config.clone();
    drop(lab.broker);
    let b = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let previous = b.owner_attempt(&lab.owner, &reference).unwrap();
    assert_eq!(previous, (plan, r, d));
    assert!(b.owner_attempt(&lab.owner, &hash(199)).is_err());
    b.transact(|db| {
        db.execute("UPDATE managed_attempts SET expires_ms=expires_ms+1", [])?;
        Ok(())
    })
    .unwrap();
    assert!(b.owner_attempt(&lab.owner, &reference).is_err());
}
