use super::*;

#[test]
fn a_booking_reopened_after_a_clock_change_cannot_be_claimed() {
    let (_dir, mut local) = setup();
    let mut original = Book::open(&local).unwrap();
    original.install_schedule().unwrap();
    let at = Sample {
        error_ms: 0,
        ..local.at
    };
    original
        .schedule(OWNER)
        .unwrap()
        .grant(TICKET, at, BUDGET)
        .unwrap();
    drop(original);
    for bad in [
        Sample {
            wake_generation: 2,
            ..at
        },
        Sample {
            monotonic_ms: 499,
            error_ms: 2,
            ..at
        },
        Sample {
            unix_ms: 99_999,
            error_ms: 2,
            ..at
        },
        Sample {
            monotonic_ms: 501,
            ..at
        },
        Sample {
            unix_ms: 100_001,
            ..at
        },
    ] {
        let mut book = Book::open(&local).unwrap();
        local.at = bad;
        assert!(TICKET.current(bad, BUDGET));
        assert!(book.schedule(OWNER).unwrap().live(bad).is_err());
        assert!(book.reserve(OWNER, TICKET, BUDGET, &local).is_err());
        assert!(book.outstanding().unwrap().is_none());
    }
    let mut book = Book::open(&local).unwrap();
    let mut scheduler = book.schedule(OWNER).unwrap();
    scheduler.cancel(TICKET).unwrap();
    let next = Reservation {
        ticket: [11; 16],
        epoch: 3,
        ..TICKET
    };
    local.observed = Some(next);
    local.at.wake_generation = 2;
    scheduler.grant(next, local.at, BUDGET).unwrap();
    assert_eq!(scheduler.live(local.at).unwrap().reservation, next);
    assert!(book.reserve(OWNER, next, BUDGET, &local).is_ok());
}

#[test]
fn a_less_certain_claim_cannot_hide_a_different_launch_clock() {
    for jump in [true, false] {
        let (_dir, mut local) = setup();
        local.at.error_ms = 5;
        let mut book = Book::open(&local).unwrap();
        book.install_schedule().unwrap();
        let issued = Sample {
            error_ms: 0,
            ..local.at
        };
        book.schedule(OWNER)
            .unwrap()
            .grant(TICKET, issued, BUDGET)
            .unwrap();
        let hold = book.reserve(OWNER, TICKET, BUDGET, &local).unwrap();
        let claim = book.bind(hold, REQUEST, LIMITS, GRANT, &local).unwrap();
        let unit = book.prepare(claim, RUNTIME).unwrap();
        let then = local.at;
        local.at.error_ms = 0;
        local.at.monotonic_ms += 1;
        if !jump {
            local.at.unix_ms += 1;
        }
        assert!(local.at.follows(then));
        assert_eq!(book.launch(unit, &mut local).is_err(), jump);
        assert_eq!(local.observed.is_some(), jump);
    }
}

#[test]
fn missing_and_unreadable_issue_clocks_cannot_restore_an_older_booking() {
    for damage in [
        "UPDATE pool SET pin=replace(pin,'scheduled-v2:', 'scheduled-v1:')",
        "ALTER TABLE bookings RENAME COLUMN issued TO old_clock",
        "UPDATE bookings SET issued='[0]'",
        "UPDATE bookings SET issued='[100501,0,0,1]'",
    ] {
        let (_dir, local) = setup();
        let mut book = Book::open(&local).unwrap();
        book.install_schedule().unwrap();
        let mut s = book.schedule(OWNER).unwrap();
        s.grant(TICKET, local.at, BUDGET).unwrap();
        assert!(s.live(local.at).is_ok());
        book.db.execute_batch(damage).unwrap();
        assert!(book.schedule(OWNER).and_then(|s| s.live(local.at)).is_err());
        assert!(book.reserve(OWNER, TICKET, BUDGET, &local).is_err());
        assert!(book.outstanding().unwrap().is_none());
    }
}

#[test]
fn cancellation_is_visible_to_another_profile_at_every_launch_boundary() {
    for step in 0..=4 {
        let (_dir, mut local) = setup();
        let mut b = Book::open(&local).unwrap();
        b.install_schedule().unwrap();
        let mut other = Book::open(&local).unwrap();
        let mut foreign = OWNER;
        foreign.instance = [1; 16];
        let mut rival = Book::open(&local).unwrap();
        let mut impostor = rival.schedule(foreign).unwrap();
        let mut s = other.schedule(OWNER).unwrap();
        let at = local.at;
        s.grant(TICKET, at, BUDGET).unwrap();
        assert!(impostor.outstanding().unwrap().is_none());
        assert!(impostor.live(at).is_err());
        assert!(impostor.cancel(TICKET).is_err());
        assert!(!s.outstanding().unwrap().unwrap().claimed);
        assert_eq!(s.live(at).unwrap().unit, None);
        let mut cancel = |s: &mut Schedule<'_>| {
            s.cancel(TICKET).unwrap();
            assert!(s.live(at).is_err());
            assert!(s.outstanding().unwrap().is_some_and(|b| b.cancelled));
            assert!(
                impostor
                    .grant(
                        Reservation {
                            epoch: 4,
                            ticket: [4; 16],
                            holder: foreign,
                            ..TICKET
                        },
                        at,
                        BUDGET
                    )
                    .is_err()
            );
        };
        let hold = b.reserve(OWNER, TICKET, BUDGET, &local).unwrap();
        assert!(s.outstanding().unwrap().unwrap().claimed);
        if step == 0 {
            cancel(&mut s);
        }
        let claim = b.bind(hold, REQUEST, LIMITS, GRANT, &local);
        if step == 0 {
            assert!(claim.is_err());
            continue;
        }
        let claim = claim.unwrap();
        assert_eq!(s.live(at).unwrap().attempt, Some(REQUEST));
        if step == 1 {
            cancel(&mut s);
        }
        let unit = b.prepare(claim, RUNTIME);
        if step == 1 {
            assert!(unit.is_err());
            continue;
        }
        let unit = unit.unwrap();
        assert_eq!(s.live(at).unwrap(), b.target(&TICKET).unwrap());
        if step == 2 {
            cancel(&mut s);
        }
        let run = b.launch(unit, &mut local);
        if step == 2 {
            assert!(run.is_err() && local.observed.is_some());
            continue;
        }
        assert_eq!(run.unwrap(), s.live(at).unwrap());
        assert!(local.observed.is_none());
        if step == 3 {
            cancel(&mut s);
        } else {
            let late = Sample {
                unix_ms: at.unix_ms + 1,
                ..at
            };
            assert!(s.live(late).is_err());
            assert_eq!(s.outstanding().unwrap().unwrap().target.reservation, TICKET);
        }
    }
}
