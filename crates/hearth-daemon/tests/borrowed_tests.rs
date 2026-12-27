//! What can use up or restore the limit for a peer.

mod book;
mod home;

use book::lease;
use hearth_client::api::Lease;
use home::*;

#[test]
fn a_publication_case_only_stops_new_work_for_that_peer() {
    let home = guild(4);
    let member = &home.members[0];
    let hold = |peer, id| {
        home.broker
            .hold_foreign_lease(peer, &member.id(), &lease(id, 1.0), 5.0)
    };
    hold(AWAY, 1).unwrap();
    home.db()
        .execute("INSERT INTO relay_jobs VALUES ('j', '{}')", [])
        .unwrap();
    home.db()
        .execute(
            "INSERT INTO peer_publications(peer, job_id, first_at, next_check, state)
         VALUES (?1, 'j', 0, 0, 'case')",
            [AWAY],
        )
        .unwrap();
    let status = open(&home.config).peer_status(AWAY).unwrap();
    assert_eq!((status.publication_cases, status.open_cases), (1, 0));
    let one = lease(1, 1.0);
    let sent = receipt(member, &one, "already promised", &[]);
    home.broker.record_delivery(AWAY, &sent, t0()).unwrap();
    assert!(
        hold(AWAY, 2)
            .unwrap_err()
            .to_string()
            .contains("publications")
    );
    hold(THIRD, 2).unwrap();
    home.submit(&manifest("ours", 1));
    assert!(home.lend(&bob(), t0()).is_some());
}

#[test]
fn a_job_older_than_ninety_days_stops_new_work_even_before_the_next_tick() {
    let home = guild(0);
    let hold = |peer, id| {
        home.broker
            .hold_foreign_lease(peer, &home.members[0].id(), &lease(id, 1.0), 5.0)
    };
    let db = home.db();
    db.execute("INSERT INTO relay_jobs VALUES ('j', '{}')", [])
        .unwrap();
    let first = chrono::Utc::now() - chrono::Duration::days(91);
    db.execute(
        "INSERT INTO peer_publications(peer, job_id, first_at, next_check) VALUES (?1, 'j', ?2, 0)",
        (AWAY, first.timestamp_millis()),
    )
    .unwrap();
    assert!(
        hold(AWAY, 1)
            .unwrap_err()
            .to_string()
            .contains("publications")
    );
    hold(THIRD, 2).unwrap();
    assert_eq!(home.broker.peer_status(AWAY).unwrap().publication_cases, 0);
    home.broker.tick(chrono::Utc::now()).unwrap();
    assert_eq!(home.broker.peer_status(AWAY).unwrap().publication_cases, 1);
}

#[test]
fn a_return_frees_room_and_a_delivery_never_does() {
    let home = guild(0);
    let member = &home.members[0];
    let broker = &home.broker;
    let room = || broker.peer_credit(AWAY).unwrap().max_quote(3.0).unwrap();
    let hold = |job: &Lease| broker.hold_foreign_lease(AWAY, &member.id(), job, 3.0);
    let one = lease(1, 2.0);
    let two = lease(2, 2.0);
    hold(&one).unwrap();
    assert_eq!(room(), 1.0);
    assert!(hold(&two).is_err());
    broker.return_foreign_lease(AWAY, &one.lease_id).unwrap();
    broker.return_foreign_lease(AWAY, &one.lease_id).unwrap();
    assert_eq!(room(), 3.0);
    assert!(hold(&one).is_err());
    assert!(
        broker
            .record_delivery(AWAY, &receipt(member, &one, "late", &[]), t0())
            .is_err()
    );
    hold(&two).unwrap();
    assert_eq!(room(), 1.0);
    let sent = receipt(member, &two, "sent", &[]);
    broker.record_delivery(AWAY, &sent, t0()).unwrap();
    open(&home.config)
        .record_delivery(AWAY, &sent, t0())
        .unwrap();
    assert!(
        broker
            .record_delivery(AWAY, &receipt(member, &two, "another", &[]), t0())
            .is_err()
    );
    assert!(broker.return_foreign_lease(AWAY, &two.lease_id).is_err());
    assert_eq!(room(), 1.0);
    hold(&lease(3, 1.0)).unwrap();
    assert_eq!(room(), 0.0);
    assert_eq!(
        broker.peer_credit(THIRD).unwrap().max_quote(3.0).unwrap(),
        3.0
    );
}

#[test]
fn the_last_decimal_quote_fits_but_one_bit_more_does_not() {
    let home = guild(0);
    let broker = &home.broker;
    let worker = &home.alice;
    let hold = |job: &Lease| broker.hold_foreign_lease(AWAY, &worker.id(), job, 1.0);
    for id in 1..=4 {
        let job = lease(id, 0.2);
        hold(&job).unwrap();
        broker
            .record_delivery(AWAY, &receipt(worker, &job, "ok", &[]), t0())
            .unwrap();
    }
    assert!(hold(&lease(5, f64::from_bits(0.2_f64.to_bits() + 1))).is_err());
    hold(&lease(5, 0.2)).unwrap();
    assert_eq!(
        broker.peer_credit(AWAY).unwrap().max_quote(1.0).unwrap(),
        0.0
    );
}

#[test]
fn only_an_undelivered_lease_frees_room_at_the_deadline() {
    let home = guild(0);
    let worker = &home.members[0];
    let sent = lease(1, 1.0);
    let idle = lease(2, 1.0);
    let broker = &home.broker;
    for job in [&sent, &idle] {
        broker
            .hold_foreign_lease(AWAY, &worker.id(), job, 2.0)
            .unwrap();
    }
    let when = idle.expires_at;
    let just_before = when - chrono::Duration::milliseconds(1);
    let first = receipt(worker, &sent, "sent", &[]);
    let late = receipt(worker, &idle, "late", &[]);
    broker.tick(just_before).unwrap();
    assert_eq!(broker.peer_credit(AWAY).unwrap().held_ncu, 2.0);
    broker.record_delivery(AWAY, &first, just_before).unwrap();
    assert!(broker.record_delivery(AWAY, &late, when).is_err());
    let again = open(&home.config);
    again.tick(when).unwrap();
    again.record_delivery(AWAY, &first, when).unwrap();
    assert!(again.record_delivery(AWAY, &late, just_before).is_err());
    let credit = again.peer_credit(AWAY).unwrap();
    assert_eq!(credit.held_ncu, 0.0);
    assert_eq!(credit.delivered_ncu, 1.0);
    assert_eq!(credit.max_quote(2.0).unwrap(), 1.0);
    assert!(
        again
            .hold_foreign_lease(AWAY, &worker.id(), &idle, 2.0)
            .is_err()
    );
}

#[test]
fn even_the_smallest_lease_must_count_if_it_arrives_last() {
    let home = sleeping_guild(|config| config.policy.max_ncu_per_shard = f64::MAX);
    let broker = &home.broker;
    let worker = &home.members[0];
    let large = 2_f64.powi(53);
    let hold = |job: &Lease| broker.hold_foreign_lease(AWAY, &worker.id(), job, large + 2.0);
    let small = lease(1, 1.0);
    let big = lease(2, large);
    hold(&small).unwrap();
    assert!(hold(&big).is_err());
    broker.return_foreign_lease(AWAY, &small.lease_id).unwrap();
    hold(&big).unwrap();
    assert!(hold(&lease(3, 1.0)).is_err());
    broker
        .record_delivery(AWAY, &receipt(worker, &big, "done", &[]), t0())
        .unwrap();
    assert!(hold(&lease(3, 1.0)).is_err());
    hold(&lease(3, 2.0)).unwrap();
}

#[test]
fn two_workers_cannot_spend_the_same_room() {
    let home = guild(0);
    let a = open(&home.config);
    let b = open(&home.config);
    for broker in [&a, &b] {
        assert_eq!(
            broker.peer_credit(AWAY).unwrap().max_quote(1.0).unwrap(),
            1.0
        );
    }
    let start = std::sync::Barrier::new(2);
    let hold = |broker: &hearth_daemon::Broker, id: u32| {
        start.wait();
        broker.hold_foreign_lease(AWAY, &home.members[id as usize].id(), &lease(id, 1.0), 1.0)
    };
    std::thread::scope(|s| {
        let one = s.spawn(|| hold(&a, 0));
        let two = hold(&b, 1);
        assert_ne!(one.join().unwrap().is_ok(), two.is_ok());
    });
    assert_eq!(a.peer_credit(AWAY).unwrap().held_ncu, 1.0);
}

#[test]
fn only_the_member_on_the_lease_can_deliver_its_result() {
    let mut home = guild(0);
    let broker = &home.broker;
    let worker = &home.alice;
    let hold = |job: &Lease| broker.hold_foreign_lease(AWAY, &worker.id(), job, 3.0);
    let job = lease(1, 2.0);
    for bad in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        assert!(hold(&lease(1, bad)).is_err());
    }
    let mut bad = job.clone();
    bad.lease_id = "../other".into();
    assert!(hold(&bad).is_err());
    assert!(
        broker
            .hold_foreign_lease(AWAY, &bob().id(), &job, 3.0)
            .is_err()
    );
    hold(&job).unwrap();
    let sent = receipt(worker, &job, "text", &[]);
    let mut altered = sent.clone();
    altered.output_sha256 = "other".into();
    let fake = node("alice", HOME, 93);
    let mut other_shard = sent.clone();
    other_shard.shard_index = 2;
    let mut other_job = sent.clone();
    other_job.job_id = "x".into();
    let mut other_runtime = sent.clone();
    other_runtime.runtime = MLX.into();
    for wrong in [
        altered,
        receipt(&fake, &job, "text", &[]),
        receipt(&home.members[0], &job, "text", &[]),
        other_shard.signed(&worker.key),
        other_job.signed(&worker.key),
        other_runtime.signed(&worker.key),
    ] {
        assert!(broker.record_delivery(AWAY, &wrong, t0()).is_err());
    }
    assert!(broker.record_delivery(THIRD, &sent, t0()).is_err());
    assert_eq!(broker.peer_credit(AWAY).unwrap().delivered_ncu, 0.0);
    home.config.peers[0].closing = true;
    let closing = open(&home.config);
    assert!(
        closing
            .hold_foreign_lease(AWAY, &worker.id(), &lease(2, 1.0), 3.0)
            .is_err()
    );
    closing.record_delivery(AWAY, &sent, t0()).unwrap();
    assert_eq!(broker.peer_credit(AWAY).unwrap().delivered_ncu, 2.0);
}
