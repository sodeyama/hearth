use super::screen::{Rig, install};
use super::*;
use hearth_client::{
    managed::{Ending, Handback, Surrender},
    scoped::{Bid, NoStart},
};

#[test]
fn an_unreturned_dry_bid_on_a_revoked_device_only_blocks_overlapping_snapshots() {
    use hearth_client::device::{Command, OwnerRequest, Response, Scope};
    let home = Lab::new();
    let provider = Lab::for_domain("provider.example");
    let h = &home.broker;
    let p = &provider.broker;
    let who = participant(&provider, 41);
    let first = install(&provider, &who, 41, 1);
    let neighbor = install(&provider, &who, 41, 2);
    let link = locks::link(h, p);
    let s = locks::prepare(&home, std::slice::from_ref(&who), 1);
    let rig = Rig::new(&home, &provider, Some(&link), &s, &first, 41, 1);
    let local = || rig.local();
    let bid = p.reserve_scoped(h, &rig.offer(&local)).unwrap();
    let control = |command| {
        let now = Utc::now();
        let body = OwnerRequest {
            version: 1,
            broker_key: who.guild.key.clone(),
            command,
        };
        let request = crate::SignedRequest {
            signed_at: now,
            sha256: hearth_client::auth::sha256_hex(&serde_json::to_vec(&body).unwrap()),
        };
        p.owner_control(&who.member, &request, &body, now)
            .unwrap()
            .data
    };
    control(Command::Revoke {
        target: first.device.target.clone(),
    });
    let inspect = |n, scope| {
        let Response::Stop { targets, .. } = control(Command::Stop {
            request_id: id(n),
            scope,
        }) else {
            panic!()
        };
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].target, neighbor.device.target);
        p.managed_stop_barrier(&neighbor, &id(n)).is_ok()
    };
    assert!(!inspect(120, Scope::All));
    assert!(inspect(
        121,
        Scope::One {
            target: neighbor.device.target.clone()
        }
    ));
    let evidence = proof(&rig, &bid, 1);
    p.release_scoped(h, &rig.job, &rig.route, &bid, &evidence)
        .unwrap();
    assert!(!inspect(120, Scope::All));
    assert!(inspect(122, Scope::All));
}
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

#[test]
fn home_receipt_time_bounds_the_next_choice_even_when_the_provider_finished_earlier() {
    let l = Lab::new();
    let w = participant(&l, 41);
    let other = participant(&l, 42);
    let pin = install(&l, &w, 41, 1);
    let second = install(&l, &other, 42, 2);
    let file = locks::prepare(&l, &[w, other], 7);
    let b = &l.broker;
    let r = Rig::new(&l, &l, None, &file, &pin, 41, 1);
    let later = Rig::new(&l, &l, None, &file, &second, 42, 2);
    let on = || r.local();
    let x = r.offer(&on);
    let bid = b.reserve_scoped(b, &x).unwrap();
    let selected = b.choose_scoped(b, &x, &bid).unwrap().unwrap();
    let end = b
        .release_scoped(b, &r.job, &r.route, &bid, &proof(&r, &bid, 1))
        .unwrap();
    let received = end.body.issued + 10_000;
    assert!(received > selected.choice.body.issued);
    assert!(b.acknowledge_return_at(&r.job, &end, || received).unwrap());
    let next = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let other = || later.local();
    assert!(!next.ready_scoped(&next, &later.offer(&other)));
    assert!(next.reserve_scoped(&next, &later.offer(&other)).is_err());
    next.transact(|db| {
        let last: i64 = db.query_row("SELECT observed_ms FROM scoped_clock", [], |r| r.get(0))?;
        assert_eq!(last, received);
        Ok(())
    })
    .unwrap();
}
