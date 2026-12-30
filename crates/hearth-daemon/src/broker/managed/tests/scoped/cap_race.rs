use super::*;
use super::{
    assess::terms,
    release::proof,
    screen::{Rig, install},
};
use hearth_client::scoped::{Assessment, Limits, Preparation, Selection};
use std::sync::Barrier;

#[test]
fn concurrent_preparations_share_the_lower_concurrency_limit_until_release() {
    let l = Lab::new();
    let w = participant(&l, 41);
    let u = participant(&l, 42);
    let h = &l.broker;
    let hosts = [install(&l, &w, 41, 1), install(&l, &u, 42, 2)];
    let file = locks::prepare(&l, &[w, u], 7);
    let rigs = [
        Rig::new(&l, &l, None, &file, &hosts[0], 41, 1),
        Rig::new(&l, &l, None, &file, &hosts[1], 42, 2),
    ];
    let select = |r: &Rig| {
        let local = || r.local();
        let x = r.offer(&local);
        let b = h.reserve_scoped(h, &x).unwrap();
        let s = h.choose_scoped(h, &x, &b).unwrap().unwrap();
        let caps = terms(&l, &l, &s, 1, 2.5);
        (s, caps)
    };
    let claims: [(Selection, Limits); 2] = [select(&rigs[0]), select(&rigs[1])];
    let restart = Broker::open(h.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let start = Barrier::new(2);
    let prepare = |b: &Broker, i: usize| -> Option<Preparation> {
        let r = &rigs[i];
        let (s, caps) = &claims[i];
        start.wait();
        b.prepare_scoped_budget(b, &r.offer(&|| r.local()), s, caps)
            .unwrap()
    };
    let (x, y) = std::thread::scope(|group| {
        let left = group.spawn(|| prepare(h, 0));
        let other = prepare(&restart, 1);
        (left.join().unwrap(), other)
    });
    let (i, prepared) = match (x, y) {
        (Some(p), None) => (0, p),
        (None, Some(p)) => (1, p),
        _ => panic!("expected a single preparation"),
    };
    let other = &rigs[1 - i];
    let (s, caps) = &claims[1 - i];
    let check = || {
        h.assess_scoped(h, &other.offer(&|| other.local()), s, caps)
            .unwrap()
    };
    assert_eq!(check(), Assessment::ConcurrentLimit);
    let r = &rigs[i];
    let used = &claims[i].0;
    assert!(
        h.commit_scoped_budget(h, &r.offer(&|| None), used, &prepared)
            .is_err()
    );
    assert_eq!(check(), Assessment::ConcurrentLimit);
    assert!(
        h.commit_scoped_budget(h, &r.offer(&|| r.local()), used, &prepared)
            .unwrap()
            .is_some()
    );
    let no_start = proof(r, &used.bid, i as u8 + 1);
    let end = h
        .release_scoped(h, &r.job, &r.route, &used.bid, &no_start)
        .unwrap();
    assert_eq!(check(), Assessment::ConcurrentLimit);
    assert!(h.acknowledge_scoped_return(&r.job, &end).unwrap());
    assert!(matches!(check(), Assessment::Eligible { .. }));
}
