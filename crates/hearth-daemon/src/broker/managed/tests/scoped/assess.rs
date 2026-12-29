use super::screen::{Rig, install};
use super::*;
use hearth_client::{
    api::LeaseRequest,
    scoped::{Assessment, Limits, Route, Selection, Terms},
};
use hearth_core::WorkloadPrimitive;

pub(super) fn terms(a: &Lab, b: &Lab, s: &Selection, max_open: u32, amount: f64) -> Limits {
    for_route(a, b, &s.route, max_open, amount)
}

pub(super) fn for_route(a: &Lab, b: &Lab, route: &Route, max_open: u32, amount: f64) -> Limits {
    let now = Utc::now().timestamp_millis();
    let issue = |l: &Lab| {
        Terms {
            route: route.reference(),
            issuer: l.owner.guild.clone(),
            max_open,
            exposure_ncu: amount,
            issued: now,
            expires: route.expires(),
        }
        .sign(l.broker.control_key.as_ref().unwrap())
        .unwrap()
    };
    Limits {
        home: issue(a),
        provider: (!std::ptr::eq(a, b)).then(|| issue(b)),
    }
}

#[test]
fn an_authorized_poll_can_resume_the_same_choice_when_reviewers_arrive() {
    use super::witness::reopen;
    use crate::ScopedPull;
    let a = Lab::new();
    let b = Lab::for_domain("away.example");
    let (h, p) = (&a.broker, &b.broker);
    let link = locks::link(h, p);
    let writer = participant(&b, 41);
    let pin = install(&b, &writer, 41, 1);
    let file = locks::prepare(&a, &[writer], 7);
    let r = Rig::new(&a, &b, Some(&link), &file, &pin, 41, 1);
    let local = || r.local();
    let x = r.offer(&local);
    let limits = for_route(&a, &b, &r.route, 4, 25.0);
    let mut missing = limits.clone();
    missing.provider = None;
    assert!(p.pull_scoped_trial(h, &x, &missing).is_err());
    assert!(p.recover_scoped_bid(&pin, &r.p).is_err());
    for n in 61..63 {
        advertise(&a, &participant(&a, n), 2, 1);
    }
    let waiting = p.pull_scoped_trial(h, &x, &limits).unwrap();
    assert_eq!(
        reopen(p)
            .pull_scoped_trial(&reopen(h), &x, &limits)
            .unwrap(),
        waiting
    );
    let ScopedPull::Deferred {
        choice,
        reason: Some(Assessment::AuditorsUnavailable),
    } = waiting
    else {
        panic!()
    };
    assert_eq!(choice.choice.body.shard, 0);
    advertise(&a, &participant(&a, 63), 2, 1);
    let done = p.pull_scoped_trial(h, &x, &limits).unwrap();
    assert_eq!(
        done,
        reopen(p)
            .pull_scoped_trial(&reopen(h), &x, &limits)
            .unwrap()
    );
    let ScopedPull::Committed {
        choice: matched,
        budget,
    } = done
    else {
        panic!()
    };
    assert_eq!(choice, matched);
    assert_eq!(budget.preparation.limits, limits);
    assert_eq!(choice.bid, p.recover_scoped_bid(&pin, &r.p).unwrap());
    assert!(p.pull_scoped_trial(h, &r.offer(&|| None), &limits).is_err());
    assert!(p.pull_scoped_trial(h, &x, &missing).is_err());
    let changed = for_route(&a, &b, &r.route, 1, 13.0);
    assert!(p.pull_scoped_trial(h, &x, &changed).is_err());
    assert_eq!(choice.bid, p.recover_scoped_bid(&pin, &r.p).unwrap());
    for (db, n, m) in [(h, 1, 0), (p, 0, 1)] {
        db.transact(|db| {
            let actual: (u32, u32, u32, u32, u32) = db.query_row(
                "SELECT
                (SELECT COUNT(*) FROM scoped_choices),
                (SELECT COUNT(*) FROM scoped_commitments),
                (SELECT COUNT(*) FROM scoped_bids),
                (SELECT COUNT(*) FROM scoped_preparations),
                (SELECT COUNT(*) FROM leases)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            assert_eq!(actual, (n, n, m, m, 0));
            Ok(())
        })
        .unwrap();
    }
}
#[test]
fn the_reason_must_survive_the_second_assessment_of_the_same_choice() {
    use super::witness::reopen;
    use crate::ScopedPull;
    let a = Lab::new();
    let b = Lab::for_domain("away.example");
    let (h, p) = (&a.broker, &b.broker);
    let link = locks::link(h, p);
    let writer = participant(&b, 41);
    let pin = install(&b, &writer, 41, 1);
    let file = locks::prepare(&a, &[writer], 7);
    let r = Rig::new(&a, &b, Some(&link), &file, &pin, 41, 1);
    let local = || r.local();
    let x = r.offer(&local);
    let limits = for_route(&a, &b, &r.route, 4, 0.0);
    for i in 61..63 {
        advertise(&a, &participant(&a, i), 2, 1);
    }
    let ScopedPull::Deferred {
        choice,
        reason: Some(first),
    } = p.pull_scoped_trial(h, &x, &limits).unwrap()
    else {
        panic!()
    };
    assert_eq!(first, Assessment::AuditorsUnavailable);
    advertise(&a, &participant(&a, 63), 2, 1);
    let home = reopen(h);
    let provider = reopen(p);
    let changed = provider
        .describe_deferral(&home, &x, choice.clone(), &limits, first)
        .unwrap();
    assert_eq!(
        changed,
        ScopedPull::Deferred {
            choice: choice.clone(),
            reason: None
        }
    );
    let again = provider.pull_scoped_trial(&home, &x, &limits).unwrap();
    assert_eq!(
        again,
        ScopedPull::Deferred {
            choice,
            reason: Some(Assessment::ExposureLimit)
        }
    );
    assert!(p.jobs().unwrap().is_empty());
    assert!(h.jobs().unwrap().is_empty());
}
pub(super) fn advertise(l: &Lab, m: &Account, memory: u32, age: i64) {
    let at = Utc::now() - chrono::Duration::seconds(age);
    let offer = LeaseRequest {
        runtimes: vec![crate::MlxRuntime::reference()],
        vram_gb: memory,
        primitives: vec![WorkloadPrimitive::EvalShard],
    };
    l.broker
        .transact(|db| {
            store::save_offer(db, &m.member, &offer, at - chrono::Duration::days(1), at)?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn only_independent_home_members_and_one_capable_machine_each_count() {
    let a = Lab::new();
    let b = Lab::for_domain("z.example");
    let link = locks::link(&a.broker, &b.broker);
    let writer = participant(&b, 41);
    let pin = install(&b, &writer, 41, 1);
    let file = locks::prepare(&a, &[writer], 7);
    let r = Rig::new(&a, &b, Some(&link), &file, &pin, 41, 1);
    let local = || r.local();
    let x = r.offer(&local);
    let h = &a.broker;
    let p = &b.broker;
    let bid = p.reserve_scoped(h, &x).unwrap();
    let chosen = p.choose_scoped(h, &x, &bid).unwrap().unwrap();
    let limits = terms(&a, &b, &chosen, 1, 1.25);
    let check = || p.assess_scoped(h, &x, &chosen, &limits).unwrap();
    let waiting = Assessment::AuditorsUnavailable;
    assert_eq!(check(), waiting);
    advertise(&a, &a.owner, 36, 0);
    let one = participant(&a, 61);
    let two = participant(&a, 62);
    let three = participant(&a, 63);
    advertise(&a, &one, 2, 2);
    advertise(&a, &one, 8, 1);
    advertise(&a, &two, 2, 1);
    advertise(&a, &three, 5, 86401);
    assert_eq!(check(), waiting);
    advertise(&a, &three, 1, 1);
    assert_eq!(check(), waiting);
    advertise(&a, &three, 2, 0);
    assert!(matches!(check(), Assessment::Eligible { .. }));
    for (disabled, cases) in [(true, 0), (false, 1), (false, 0)] {
        h.transact(|db| {
            let mut m = require_member(db, &one.member)?;
            m.account.suspended = disabled;
            m.open_cases = cases;
            store::save_member(db, &m)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(check() == waiting, disabled || cases != 0);
    }
    let low = terms(&a, &b, &chosen, 1, 1.24);
    assert_eq!(
        p.assess_scoped(h, &x, &chosen, &low).unwrap(),
        Assessment::ExposureLimit
    );
    let mut half = limits.clone();
    half.provider = None;
    assert!(p.assess_scoped(h, &x, &chosen, &half).is_err());
    h.transact(|db| {
        let mut v = require_member(db, &a.owner.member)?;
        v.account.ncu = -25.0 + 1.25;
        v.account.updated_at = Utc::now();
        store::save_member(db, &v)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(check(), Assessment::InsufficientFunds);
    assert!(!serde_json::to_string(&waiting).unwrap().contains("member"));
}
