use super::*;
use super::{
    assess::{advertise, terms},
    release::proof,
    screen::{Rig, install},
};
use hearth_client::scoped::Assessment;

fn counts(b: &Broker) -> (u32, u32) {
    b.transact(|db|Ok(db.query_row(
        "SELECT (SELECT COUNT(*) FROM scoped_preparations),(SELECT COUNT(*) FROM scoped_commitments)",[],
        |r|Ok((r.get(0)?,r.get(1)?)))?)).unwrap()
}

#[test]
fn a_lost_provider_reply_replays_after_restart_and_holds_the_lower_credit_cap() {
    let a = Lab::new();
    let b = Lab::for_domain("away.example");
    let h = &a.broker;
    let p = &b.broker;
    let link = locks::link(h, p);
    let writer = participant(&b, 41);
    let second = participant(&b, 42);
    let first = install(&b, &writer, 41, 1);
    let next = install(&b, &second, 42, 2);
    let one = locks::prepare(&a, &[writer], 1);
    let two = locks::prepare(&a, &[second], 2);
    let x = Rig::new(&a, &b, Some(&link), &one, &first, 41, 1);
    let y = Rig::new(&a, &b, Some(&link), &two, &next, 42, 2);
    let local = || x.local();
    let other = || y.local();
    let left = x.offer(&local);
    let right = y.offer(&other);
    let choose = |offer: &crate::ScopedOffer<'_>| {
        let bid = p.reserve_scoped(h, offer).unwrap();
        p.choose_scoped(h, offer, &bid).unwrap().unwrap()
    };
    let c = choose(&left);
    let d = choose(&right);
    let low = terms(&a, &b, &c, 2, 1.25);
    let high = terms(&a, &b, &d, 8, 100.0);
    assert!(
        p.prepare_scoped_budget(h, &left, &c, &low)
            .unwrap()
            .is_none()
    );
    assert_eq!(counts(p), (0, 0));
    for i in 61..=63 {
        advertise(&a, &participant(&a, i), 2, 1);
    }
    let lost = p
        .prepare_scoped_budget(h, &left, &c, &low)
        .unwrap()
        .unwrap();
    assert_eq!(counts(p), (1, 0));
    assert_eq!(counts(h), (0, 0));
    let restart = |b: &Broker| {
        Broker::open(b.config.clone())
            .unwrap()
            .with_device_control()
            .unwrap()
    };
    let pp = restart(p);
    let hh = restart(h);
    let check = || pp.assess_scoped(&hh, &right, &d, &high).unwrap();
    assert_eq!(check(), Assessment::ExposureLimit);
    assert!(
        pp.prepare_scoped_budget(&hh, &left, &c, &terms(&a, &b, &c, 8, 100.0))
            .is_err()
    );
    let same = pp
        .prepare_scoped_budget(&hh, &left, &c, &low)
        .unwrap()
        .unwrap();
    assert_eq!(same, lost);
    let mut wrong = same.clone();
    wrong.pledge.body.charge.writer_ncu = 0.5;
    wrong.pledge = wrong
        .pledge
        .body
        .sign(pp.control_key.as_ref().unwrap())
        .unwrap();
    assert!(pp.commit_scoped_budget(&hh, &left, &c, &wrong).is_err());
    assert_eq!(counts(&hh), (0, 0));
    let ack = pp
        .commit_scoped_budget(&hh, &left, &c, &same)
        .unwrap()
        .unwrap();
    let hr = restart(h);
    assert_eq!(
        pp.commit_scoped_budget(&hr, &left, &c, &same).unwrap(),
        Some(ack)
    );
    assert_eq!(counts(&pp), (1, 0));
    assert_eq!(counts(&hr), (0, 1));
    assert_eq!(check(), Assessment::ExposureLimit);
    let release = pp
        .release_scoped(&hr, &x.job, &x.route, &c.bid, &proof(&x, &c.bid, 1))
        .unwrap();
    assert_eq!(check(), Assessment::ExposureLimit);
    assert!(hr.acknowledge_scoped_return(&x.job, &release).unwrap());
    assert!(matches!(check(), Assessment::Eligible { .. }));
    assert!(pp.commit_scoped_budget(&hr, &left, &c, &same).is_err());
    assert_eq!(counts(&pp), (1, 0));
    assert_eq!(counts(&hr), (0, 1));
    for db in [p, h, &hr, &pp] {
        db.transact(|conn| {
            assert_eq!(store::reserved_ncu(conn, &a.owner.member)?, 0.0);
            assert_eq!(
                store::borrowed::credit(conn, &a.owner.guild.domain)?,
                hearth_core::PeerCredit::default()
            );
            assert_eq!(
                store::open_leases_of(conn, &c.route.willing.body.writer.member)?,
                0
            );
            Ok(())
        })
        .unwrap();
    }
}
