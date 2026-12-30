use super::screen::{Rig, install};
use super::*;
use hearth_client::scoped::Refusal;

#[test]
fn preference_considers_only_live_proposals_and_does_not_reserve_a_machine() {
    let l = Lab::new();
    let peer = Lab::for_domain("z.example");
    let b = &l.broker;
    let home = &peer.broker;
    let doc = locks::link(home, b);
    let w = participant(&l, 41);
    let local = install(&l, &w, 41, 1);
    let remote = install(&l, &w, 41, 2);
    let f = locks::prepare(&peer, std::slice::from_ref(&w), 7);
    let s = locks::prepare(&l, &[w], 8);
    let far = Rig::new(&peer, &l, Some(&doc), &f, &remote, 41, 2);
    let near = Rig::new(&l, &l, None, &s, &local, 41, 1);
    let first = || far.local();
    let second = || near.local();
    let off = || None;
    let a = far.offer(&first);
    let c = near.offer(&second);
    assert_eq!(b.preferred_scoped(&[(home, &a), (b, &c)]).unwrap(), Some(1));
    assert_eq!(
        b.preferred_scoped(&[(home, &a), (b, &near.offer(&off))])
            .unwrap(),
        Some(0)
    );
    let cancel = Refusal {
        willingness: near.route.willing.body.reference(),
        signer: key(41).public_key(),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(41))
    .unwrap();
    b.refuse_scoped(&near.route.willing, &cancel).unwrap();
    assert_eq!(b.preferred_scoped(&[(b, &c), (home, &a)]).unwrap(), Some(1));
    assert_eq!(b.preferred_scoped(&[(b, &c)]).unwrap(), None);
    assert!(b.preferred_scoped(&[(home, &a); 33]).is_err());
    assert!(b.ready_scoped(home, &a));
    assert!(!b.ready_scoped(b, &c));
}
