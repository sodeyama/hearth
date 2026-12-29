mod pull;
use super::*;
use super::{
    release::proof,
    screen::{Rig, install},
};
use hearth_client::scoped::{Bid, Selection};
use std::{sync::Barrier, thread};

fn one(home: &Lab, writers: &[Account], n: u8) -> Submission {
    let mut file = plan(home, writers, n);
    file.manifest = file
        .manifest
        .replace("dataset_items = 16", "dataset_items = 4");
    let author = Credentials::new("github:alice", &home.owner.guild.domain, key(2));
    let review = ScopeDraft::preview(&file.manifest, &home.owner)
        .unwrap()
        .review
        .reference();
    file.approval =
        ScopeApproval::approve(&file.manifest, &author, &home.owner.guild.key, &review).unwrap();
    file.stage.body.issued = Utc::now().timestamp_millis();
    file.stage.body.review = review;
    file.stage = file.stage.body.sign(&key(2)).unwrap();
    home.broker.stage_scoped(&home.owner, &file).unwrap();
    file
}

pub(super) fn renew(r: &Rig, member: u8, n: u8) -> Rig {
    let p = Rig::evidence(
        &r.route,
        &r.p.machine.body.host,
        member,
        n,
        2,
        Utc::now().timestamp_millis(),
    );
    Rig {
        job: r.job.clone(),
        invite: r.invite.clone(),
        route: r.route.clone(),
        machine: p.machine.body.reference(),
        p,
    }
}

#[test]
fn an_automatic_poll_checks_both_terms_and_only_reserves_for_an_available_shard() {
    let l = Lab::new();
    let a = participant(&l, 41);
    let b = participant(&l, 42);
    let first = install(&l, &a, 41, 1);
    let second = install(&l, &b, 42, 2);
    let file = one(&l, &[a, b], 8);
    let x = Rig::new(&l, &l, None, &file, &first, 41, 1);
    let y = Rig::new(&l, &l, None, &file, &second, 42, 2);
    let h = &l.broker;
    let w = || x.local();
    let other = || y.local();
    let first = x.offer(&w);
    let second = y.offer(&other);
    let left = super::assess::for_route(&l, &l, &x.route, 4, 25.0);
    let right = super::assess::for_route(&l, &l, &y.route, 4, 25.0);
    assert!(h.offer_for_shard(h, &first, &right).is_err());
    let prior = h.offer_for_shard(h, &first, &left).unwrap().unwrap();
    assert!(prior.body.expires <= left.expires());
    let wrong = super::assess::for_route(&l, &l, &x.route, 5, 60.0);
    assert!(h.offer_for_shard(h, &first, &wrong).is_err());
    assert!(h.reserve_scoped(h, &first).is_err());
    assert!(h.choose_scoped(h, &first, &prior).is_err());
    assert!(h.choose_under(h, &first, &prior, Some(&wrong)).is_err());
    let chosen = h
        .choose_under(h, &first, &prior, Some(&left))
        .unwrap()
        .unwrap();
    assert!(h.assess_scoped(h, &first, &chosen, &wrong).is_err());
    assert!(h.prepare_scoped_budget(h, &first, &chosen, &wrong).is_err());
    assert_eq!(
        h.offer_for_shard(h, &first, &left).unwrap().as_ref(),
        Some(&prior)
    );
    assert!(h.offer_for_shard(h, &second, &right).unwrap().is_none());
    assert!(h.recover_scoped_bid(&y.p.machine.body.host, &y.p).is_err());
    let released = h
        .release_scoped(h, &x.job, &x.route, &prior, &proof(&x, &prior, 1))
        .unwrap();
    assert!(h.acknowledge_scoped_return(&x.job, &released).unwrap());
    assert!(h.offer_for_shard(h, &first, &left).is_err());
    let restart = super::witness::reopen(h);
    assert!(
        restart
            .offer_for_shard(&restart, &second, &right)
            .unwrap()
            .is_none()
    );
    assert!(restart.reserve_scoped(&restart, &second).is_err());
    assert!(restart.poll_managed(&y.p.request).is_err());
    let other_terms = super::assess::for_route(&l, &l, &y.route, 8, 30.0);
    assert!(
        restart
            .offer_for_shard(&restart, &second, &other_terms)
            .is_err()
    );
    let y = renew(&y, 42, 2);
    let fresh = || y.local();
    let offer = y.offer(&fresh);
    let next = h.offer_for_shard(h, &offer, &right).unwrap().unwrap();
    let replacement = h
        .choose_under(h, &offer, &next, Some(&right))
        .unwrap()
        .unwrap();
    assert_ne!(chosen.choice.body.lease, replacement.choice.body.lease);
    assert_eq!(replacement.choice.body.attempt, 2);
}
fn reserve(l: &Lab, r: &Rig) -> Signed<Bid> {
    l.broker
        .reserve_scoped(&l.broker, &r.offer(&|| r.local()))
        .unwrap()
}
fn claim(l: &Lab, r: &Rig, b: &Signed<Bid>) -> Option<Selection> {
    l.broker
        .choose_scoped(&l.broker, &r.offer(&|| r.local()), b)
        .unwrap()
}

#[test]
fn simultaneous_writers_wait_for_a_matching_return_before_an_automatic_retry() {
    let l = Lab::new();
    let a = participant(&l, 41);
    let b = participant(&l, 42);
    let first = install(&l, &a, 41, 1);
    let second = install(&l, &b, 42, 2);
    let file = one(&l, &[a, b], 8);
    let x = Rig::new(&l, &l, None, &file, &first, 41, 1);
    let y = Rig::new(&l, &l, None, &file, &second, 42, 2);
    let bx = reserve(&l, &x);
    let by = reserve(&l, &y);
    let start = Barrier::new(2);
    let (one, two) = thread::scope(|s| {
        let waiting = s.spawn(|| {
            start.wait();
            claim(&l, &x, &bx)
        });
        start.wait();
        let other = claim(&l, &y, &by);
        (waiting.join().unwrap(), other)
    });
    let (winner, bid, n, other, next) = match (one, two) {
        (Some(_), None) => (&x, &bx, 1, &y, &by),
        (None, Some(_)) => (&y, &by, 2, &x, &bx),
        _ => panic!("expected exactly one live choice"),
    };
    let broker = &l.broker;
    assert!(claim(&l, other, next).is_none());
    let end = broker
        .release_scoped(
            broker,
            &winner.job,
            &winner.route,
            bid,
            &proof(winner, bid, n),
        )
        .unwrap();
    assert!(claim(&l, other, next).is_none());
    assert!(broker.acknowledge_scoped_return(&winner.job, &end).unwrap());
    let retry = claim(&l, other, next).unwrap();
    assert_eq!((retry.choice.body.shard, retry.choice.body.attempt), (0, 2));
    assert_eq!(
        retry.route.willing.body.writer,
        other.route.willing.body.writer
    );
    assert!(!broker.acknowledge_scoped_return(&winner.job, &end).unwrap());
    assert!(broker.current_scoped(broker, &other.offer(&|| other.local()), &retry));
    assert!(
        broker
            .choose_scoped(broker, &winner.offer(&|| winner.local()), bid)
            .is_err()
    );
}

#[test]
fn a_named_writer_is_the_only_candidate_and_keeps_their_cooldown_across_hosts() {
    let l = Lab::new();
    let writer = participant(&l, 41);
    let outsider = participant(&l, 42);
    let unlisted = install(&l, &outsider, 42, 4);
    let f = one(&l, std::slice::from_ref(&writer), 7);
    let b = &l.broker;
    let other = Rig::new(&l, &l, None, &f, &unlisted, 42, 4);
    let wrong = || other.local();
    assert!(!b.ready_scoped(b, &other.offer(&wrong)));
    assert!(b.reserve_scoped(b, &other.offer(&wrong)).is_err());
    for n in 1..=3 {
        let pin = install(&l, &writer, 41, n);
        let r = Rig::new(&l, &l, None, &f, &pin, 41, n);
        let bid = reserve(&l, &r);
        let selected = claim(&l, &r, &bid);
        if n < 3 {
            assert_eq!(selected.unwrap().choice.body.attempt, u32::from(n));
        } else {
            assert!(selected.is_none());
        }
        let end = b
            .release_scoped(b, &r.job, &r.route, &bid, &proof(&r, &bid, n))
            .unwrap();
        assert_eq!(end.body.choice.is_empty(), n == 3);
        assert_eq!(b.acknowledge_scoped_return(&r.job, &end).is_ok(), n != 3);
    }
    assert!(!b.ready_scoped(b, &other.offer(&wrong)));
}
