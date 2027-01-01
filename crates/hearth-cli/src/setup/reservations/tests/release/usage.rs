use super::*;
use crate::setup::{schema::Role, settings::Profile};
use serde_json::json;

fn limits() -> Profile {
    Profile {
        roles: [Role::Worker].into(),
        settings: [
            (
                "worker.schedule".to_string(),
                json!([{"days":[4,5],"start":"00:00","end":"02:00","utc_offset_minutes":0}]),
            ),
            ("worker.daily_minutes".to_string(), json!(1)),
        ]
        .into(),
    }
}

#[test]
fn a_day_charges_the_entire_authorization_across_early_return_and_restart() {
    let (_dir, mut authority, mut book, exit) = fixture();
    let at = authority.local.at;
    let p = limits();
    book.approve_pool_profiles(&authority, 0, 0, &[&p], at)
        .unwrap();
    let charged = TICKET.ends_ms - TICKET.begins_ms;
    assert!(book.worker_time(&p, at, None).is_err());
    let usage = book.worker_time(&p, at, Some(&TICKET)).unwrap();
    assert_eq!(usage.charged_ms, charged);
    assert_eq!(usage.until_ms, TICKET.ends_ms);
    let wrong = Reservation { epoch: 3, ..TICKET };
    assert!(book.worker_time(&p, at, Some(&wrong)).is_err());
    authority.evidence = Some(exit);
    book.record_exit(&TICKET, &authority).unwrap();
    assert!(book.worker_time(&p, at, Some(&TICKET)).is_err());
    book.hand_back(&TICKET, &mut authority).unwrap();
    drop(book);
    let mut book = Book::open(&authority).unwrap();
    assert!(book.worker_time(&p, at, Some(&TICKET)).is_err());
    let next = book.worker_time(&p, at, None).unwrap();
    assert_eq!(next.charged_ms, charged);
    assert_eq!(next.until_ms, 99_500 + 60_000 - charged);
    let mut larger = p.clone();
    larger
        .settings
        .insert("worker.daily_minutes".into(), json!(60));
    book.approve_pool_profiles(&authority, 1, 0, &[&larger], at)
        .unwrap();
    assert_eq!(book.worker_time(&larger, at, None).unwrap(), next);
    let mut changed = p.clone();
    changed.settings.get_mut("worker.schedule").unwrap()[0]["utc_offset_minutes"] = json!(15);
    assert!(book.worker_time(&changed, at, None).is_err());
    let tomorrow = Sample {
        unix_ms: at.unix_ms + 86_400_000,
        ..at
    };
    let new_day = book.worker_time(&larger, tomorrow, None).unwrap();
    assert_eq!(new_day.charged_ms, 0);
    assert_eq!(new_day.until_ms, tomorrow.unix_ms - 500 + 3_600_000);
    drop(book);
    let mut recovered = Book::open(&authority).unwrap();
    assert!(recovered.worker_time(&p, at, None).is_err());
}

#[test]
fn a_shared_booking_charges_once_and_cancellation_closes_the_slot() {
    let (_dir, local) = setup();
    let mut book = Book::open(&local).unwrap();
    let p = limits();
    let at = local.at;
    book.approve_pool_profiles(&local, 0, 0, &[&p], at).unwrap();
    book.install_schedule().unwrap();
    assert_eq!(book.worker_time(&p, at, None).unwrap().charged_ms, 0);
    book.schedule(OWNER)
        .unwrap()
        .grant(TICKET, at, BUDGET)
        .unwrap();
    let booked = book.worker_time(&p, at, Some(&TICKET)).unwrap();
    assert_eq!(
        booked.until_ms,
        TICKET.ends_ms - i64::try_from(BUDGET.get()).unwrap()
    );
    assert!(book.worker_time(&p, at, None).is_err());
    let _hold = book.reserve(OWNER, TICKET, BUDGET, &local).unwrap();
    assert_eq!(book.worker_time(&p, at, Some(&TICKET)).unwrap(), booked);
    book.schedule(OWNER).unwrap().cancel(TICKET).unwrap();
    assert!(book.worker_time(&p, at, Some(&TICKET)).is_err());
    assert!(book.worker_time(&p, at, None).is_err());
}

#[test]
fn missing_accounting_or_insufficient_allowance_blocks_admission() {
    let (_dir, mut local) = setup();
    let mut book = Book::open(&local).unwrap();
    let p = limits();
    let at = local.at;
    book.approve_pool_profiles(&local, 0, 0, &[&p], at).unwrap();
    let long = Reservation {
        ends_ms: TICKET.begins_ms + 60_001,
        ..TICKET
    };
    local.observed = Some(long);
    let _hold = book.reserve(OWNER, long, BUDGET, &local).unwrap();
    assert!(book.worker_time(&p, at, Some(&long)).is_err());
    book.db.execute("DELETE FROM accounting", []).unwrap();
    let mut more = p;
    more.settings
        .insert("worker.daily_minutes".into(), json!(10));
    assert!(book.worker_time(&more, at, Some(&long)).is_err());
}

#[test]
fn the_booking_clock_and_shutdown_margin_apply_to_its_own_slot_after_restart() {
    let (_dir, local) = setup();
    let mut book = Book::open(&local).unwrap();
    let p = limits();
    let at = local.at;
    book.approve_pool_profiles(&local, 0, 0, &[&p], at).unwrap();
    book.install_schedule().unwrap();
    book.schedule(OWNER)
        .unwrap()
        .grant(TICKET, at, BUDGET)
        .unwrap();
    let _held = book.reserve(OWNER, TICKET, BUDGET, &local).unwrap();
    drop(book);
    let mut book = Book::open(&local).unwrap();
    let target = book.target(&TICKET).unwrap();
    let mut allowed = |sample| book.checked_time(&p, sample, Some(&TICKET), Some(&target));
    assert_eq!(
        allowed(at).unwrap().until_ms,
        at.unix_ms + i64::from(at.error_ms) + 1
    );
    assert!(
        allowed(Sample {
            wake_generation: at.wake_generation + 1,
            ..at
        })
        .is_err()
    );
    assert!(
        allowed(Sample {
            monotonic_ms: 0,
            ..at
        })
        .is_err()
    );
    assert!(
        allowed(Sample {
            monotonic_ms: at.monotonic_ms + 1001,
            ..at
        })
        .is_err()
    );
    assert_eq!(
        allowed(at).unwrap().until_ms,
        at.unix_ms + i64::from(at.error_ms) + 1
    );
    for delta in [1u64, 2] {
        assert!(
            allowed(Sample {
                unix_ms: at.unix_ms + delta as i64,
                monotonic_ms: at.monotonic_ms + delta,
                ..at
            })
            .is_err()
        );
    }
    assert_eq!(book.outstanding().unwrap(), Some(TICKET));
}

#[test]
fn approval_while_another_profile_holds_the_slot_sets_the_floor_without_an_intake() {
    let (_dir, mut authority, mut book, exit) = fixture();
    let at = authority.local.at;
    let mut a = limits();
    a.settings.insert("worker.daily_minutes".into(), json!(60));
    let mut b = limits();
    b.settings.insert(
        "worker.schedule".into(),
        json!([{"days":[4],"start":"03:00","end":"04:00","utc_offset_minutes":0}]),
    );
    assert_eq!(book.pool_profile_revision().unwrap(), 0);
    assert!(book.worker_time(&a, at, Some(&TICKET)).is_err());
    assert_eq!(
        book.approve_pool_profiles(&authority, 0, 0, &[&a], at)
            .unwrap(),
        1
    );
    assert!(book.worker_time(&a, at, Some(&TICKET)).is_ok());
    assert!(
        book.approve_pool_profiles(&authority, 0, 0, &[&b], at)
            .is_err()
    );
    assert_eq!(
        book.approve_pool_profiles(&authority, 1, 0, &[&a, &b], at)
            .unwrap(),
        2
    );
    assert!(book.worker_time(&b, at, None).is_err());
    assert!(
        book.approve_pool_profiles(&authority, 2, 15, &[], at)
            .is_err()
    );
    assert_eq!(
        book.approve_pool_profiles(&authority, 2, 0, &[&a], at)
            .unwrap(),
        3
    );
    authority.evidence = Some(exit);
    book.record_exit(&TICKET, &authority).unwrap();
    book.hand_back(&TICKET, &mut authority).unwrap();
    drop(book);
    let mut book = Book::open(&authority).unwrap();
    assert_eq!(book.pool_profile_revision().unwrap(), 3);
    let charged = TICKET.ends_ms - TICKET.begins_ms;
    assert_eq!(
        book.worker_time(&a, at, None).unwrap().until_ms,
        99_500 + 60_000 - charged
    );
    let unapproved = limits();
    assert!(book.worker_time(&unapproved, at, None).is_err());
    assert!(
        book.approve_pool_profiles(
            &authority,
            3,
            0,
            &[&a],
            Sample {
                unix_ms: at.unix_ms - 1,
                ..at
            }
        )
        .is_err()
    );
    assert!(
        book.approve_pool_profiles(
            &authority,
            3,
            0,
            &[&a],
            Sample {
                unix_ms: 86_400_000,
                ..at
            }
        )
        .is_err()
    );
    book.approve_pool_profiles(&authority, 3, 0, &[], at)
        .unwrap();
    assert!(book.worker_time(&a, at, None).is_err());
}

#[test]
fn midnight_keeps_the_old_zero_limit_when_the_first_approval_raises_it() {
    let (_dir, local) = setup();
    let mut book = Book::open(&local).unwrap();
    let at = local.at;
    let mut p = limits();
    p.settings.get_mut("worker.schedule").unwrap()[0]["days"] = json!([4, 5, 6]);
    let mut off = p.clone();
    off.settings.insert("worker.daily_minutes".into(), json!(0));
    book.approve_pool_profiles(&local, 0, 0, &[&p, &off], at)
        .unwrap();
    assert!(book.worker_time(&p, at, None).is_err());
    let tomorrow = Sample {
        unix_ms: at.unix_ms + 86_400_000,
        ..at
    };
    book.approve_pool_profiles(&local, 1, 0, &[&p], tomorrow)
        .unwrap();
    assert!(book.worker_time(&p, tomorrow, None).is_err());
    let saturday = Sample {
        unix_ms: at.unix_ms + 2 * 86_400_000,
        ..at
    };
    assert_eq!(
        book.worker_time(&p, saturday, None).unwrap().until_ms,
        saturday.unix_ms - 500 + 60_000
    );
}
