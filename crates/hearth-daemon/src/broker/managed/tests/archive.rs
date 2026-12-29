use super::*;

#[test]
fn a_stored_decision_is_recoverable_without_reviving_a_withdrawn_offer() {
    let lab = Lab::new();
    let (plan, p) = queue::prepare(&lab, 2, 17);
    let b = &lab.broker;
    let reference = plan.order.body.reference();
    assert!(b.owner_plan(&lab.owner, &reference).is_err());
    b.enqueue_at(&plan, || BASE + 155).unwrap();
    b.withdraw_permission_at(&p[0].host, &plan.offers[0].body.reference(), || BASE + 160)
        .unwrap();
    let config = b.config.clone();
    drop(lab.broker);
    let b = Broker::open(config).unwrap().with_device_control().unwrap();
    assert_eq!(b.owner_plan(&lab.owner, &reference).unwrap(), plan);
    let mut other = lab.owner.clone();
    other.key = key(10).public_key();
    other.member = "github:bob@home.example".into();
    b.add_member(
        Identity::new("github:bob", "home.example", other.key.clone()),
        instant(BASE + 200),
    )
    .unwrap();
    assert!(b.owner_plan(&other, &reference).is_err());
    b.transact(|db| {
        db.execute("UPDATE managed_jobs SET manifest=manifest||' '", [])?;
        Ok(())
    })
    .unwrap();
    assert!(b.owner_plan(&lab.owner, &reference).is_err());
}

#[test]
fn slot_lookup_never_discards_missing_or_reordered_consent() {
    let lab = Lab::new();
    let (plan, _) = queue::prepare(&lab, 2, 16);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 155).unwrap();
    b.transact(|db| {
        db.execute(
            "UPDATE managed_candidates SET ordinal=3 WHERE ordinal=0",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    let reference = plan.order.body.reference();
    assert!(b.owner_plan(&lab.owner, &reference).is_err());
    b.transact(|db| {
        db.execute("DELETE FROM managed_candidates WHERE ordinal=3", [])?;
        Ok(())
    })
    .unwrap();
    assert!(b.owner_plan(&lab.owner, &reference).is_err());
}
