use super::screen::{Rig, install};
use super::*;
use hearth_client::scoped::Refusal;

#[test]
fn a_private_choice_survives_restart_but_a_stop_or_withdrawal_blocks_access() {
    let home = Lab::new();
    let l = Lab::for_domain("b.example");
    let w = participant(&l, 41);
    let pin = install(&l, &w, 41, 1);
    let a = &home.broker;
    let b = &l.broker;
    let doc = locks::link(a, b);
    let s = locks::prepare(&home, &[w], 5);
    let r = Rig::new(&home, &l, Some(&doc), &s, &pin, 41, 1);
    let local = || r.local();
    let x = r.offer(&local);
    let bid = b.reserve_scoped(a, &x).unwrap();
    assert!(b.choose_scoped(a, &r.offer(&|| None), &bid).is_err());
    let selected = b.choose_scoped(a, &x, &bid).unwrap().unwrap();
    assert_eq!(selected.choice.body.shard, 0);
    assert_eq!(selected.choice.body.attempt, 1);
    assert!(b.current_scoped(a, &x, &selected));
    let next = Broker::open(a.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert_eq!(
        b.choose_scoped(&next, &x, &bid).unwrap(),
        Some(selected.clone())
    );
    assert!(!b.current_scoped(&next, &r.offer(&|| None), &selected));
    let end = Refusal {
        willingness: r.route.willing.body.reference(),
        signer: key(41).public_key(),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(41))
    .unwrap();
    next.refuse_scoped(&r.route.willing, &end).unwrap();
    assert!(!b.current_scoped(&next, &x, &selected));
    assert!(b.choose_scoped(&next, &x, &bid).is_err());
    next.transact(|db| {
        let public: String = db.query_row(
            "SELECT CAST(route AS TEXT)||CAST(bid AS TEXT)||CAST(choice AS TEXT)
               FROM scoped_choices WHERE returned_ms IS NULL",
            [],
            |r| r.get(0),
        )?;
        for field in [
            &pin.pool,
            &pin.enforcer,
            &pin.device.execution,
            &pin.device.target.id,
            &pin.instance,
            &r.p.request.hold.body.reservation,
        ] {
            assert!(!public.contains(field));
        }
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM scoped_bids", [], |r| r
                .get::<_, u32>(0))?,
            0
        );
        Ok(())
    })
    .unwrap();
}
