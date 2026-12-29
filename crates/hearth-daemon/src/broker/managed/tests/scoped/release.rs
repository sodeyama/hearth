use super::screen::{Rig, install};
use super::*;
use hearth_client::{
    managed::{Ending, Handback, Surrender},
    scoped::{Bid, NoStart},
};

pub(super) fn proof(r: &Rig, bid: &Signed<Bid>, n: u8) -> NoStart {
    let at = Utc::now().timestamp_millis();
    let handback = Handback {
        grant: bid.body.reference(),
        reservation: r.p.request.hold.body.reservation.clone(),
        unit: String::new(),
        ending: Ending::NoStart,
        result: String::new(),
        exit: hash(71),
        confirmation: hash(72),
        observed: at,
    }
    .sign(&key(n + 120))
    .unwrap();
    let surrender = Surrender {
        grant: handback.body.grant.clone(),
        handback: handback.body.reference(),
        issued: at,
    }
    .sign(&key(n + 100))
    .unwrap();
    NoStart {
        handback,
        surrender,
    }
}

#[test]
fn only_an_exact_return_can_retire_a_choice_and_the_two_databases_recover_independently() {
    let home = Lab::new();
    let l = Lab::for_domain("c.example");
    let w = participant(&l, 41);
    let h = install(&l, &w, 41, 1);
    let a = &home.broker;
    let b = &l.broker;
    let doc = locks::link(a, b);
    let s = locks::prepare(&home, &[w], 1);
    let r = Rig::new(&home, &l, Some(&doc), &s, &h, 41, 1);
    let local = || r.local();
    let x = r.offer(&local);
    let bid = b.reserve_scoped(a, &x).unwrap();
    let choice = b.choose_scoped(a, &x, &bid).unwrap().unwrap();
    let good = proof(&r, &bid, 1);
    let mut bad = good.clone();
    bad.surrender = bad.surrender.body.sign(&key(102)).unwrap();
    assert!(b.release_scoped(a, &r.job, &r.route, &bid, &bad).is_err());
    assert!(b.current_scoped(a, &x, &choice));
    let end = Close {
        job: r.job.clone(),
        stage: s.stage.body.reference(),
        request: id(122),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(2))
    .unwrap();
    a.close_scoped(&home.owner, &end).unwrap();
    let signed = b.release_scoped(a, &r.job, &r.route, &bid, &good).unwrap();
    assert!(!b.current_scoped(a, &x, &choice));
    let remote = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let next = Broker::open(a.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let same = remote
        .release_scoped(&next, &r.job, &r.route, &bid, &good)
        .unwrap();
    assert_eq!(same, signed);
    let mut wrong = same.clone();
    wrong.body.choice.clear();
    wrong = wrong
        .body
        .sign(remote.control_key.as_ref().unwrap())
        .unwrap();
    assert!(next.acknowledge_scoped_return(&r.job, &wrong).is_err());
    assert!(next.acknowledge_scoped_return(&r.job, &same).unwrap());
    assert!(!next.acknowledge_scoped_return(&r.job, &signed).unwrap());
    assert_eq!(
        remote
            .release_scoped(&next, &r.job, &r.route, &bid, &good)
            .unwrap(),
        signed
    );
    remote
        .transact(|db| {
            assert_eq!(store::active_leases_of(db, &h.owner.member)?, 0);
            Ok(())
        })
        .unwrap();
}
