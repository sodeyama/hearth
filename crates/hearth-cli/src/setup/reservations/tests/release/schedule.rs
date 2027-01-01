use super::*;

const RIVAL: Holder = Holder {
    owner: [51; 32],
    ..OWNER
};
const NEXT: Reservation = Reservation {
    epoch: 3,
    ticket: [42; 16],
    holder: RIVAL,
    ..TICKET
};

#[test]
fn scheduling_stays_pinned_to_one_unused_shared_pool() {
    let (_dir, mut local) = setup();
    let mut old = Book::open(&local).unwrap();
    assert!(old.schedule(OWNER).is_err());
    let mut book = Book::open(&local).unwrap();
    book.install_schedule().unwrap();
    assert!(book.install_schedule().is_err());
    assert!(old.reserve(OWNER, TICKET, BUDGET, &local).is_err());

    let at = local.at;
    let mut owner = book.schedule(OWNER).unwrap();
    let mut wrong = TICKET;
    wrong.pool.physical = [23; 32];
    assert!(owner.grant(NEXT, at, BUDGET).is_err());
    assert!(owner.grant(wrong, at, BUDGET).is_err());
    let late = Sample {
        error_ms: 501,
        ..at
    };
    assert!(owner.grant(TICKET, late, BUDGET).is_err());
    owner.grant(TICKET, at, BUDGET).unwrap();
    assert!(owner.cancel(NEXT).is_err());
    let mut changed = TICKET;
    changed.ends_ms += 1;
    assert!(owner.cancel(changed).is_err());
    owner.cancel(TICKET).unwrap();
    assert!(owner.grant(TICKET, at, BUDGET).is_err());
    assert!(old.reserve(OWNER, TICKET, BUDGET, &local).is_err());

    let mut rival = old.schedule(RIVAL).unwrap();
    let replay = Reservation { epoch: 1, ..NEXT };
    let reused = Reservation {
        ticket: TICKET.ticket,
        ..NEXT
    };
    assert!(rival.grant(replay, at, BUDGET).is_err());
    assert!(rival.grant(reused, at, BUDGET).is_err());
    rival.grant(NEXT, at, BUDGET).unwrap();
    assert!(book.outstanding().unwrap().is_none());
    book.db.execute_batch("DROP TABLE bookings").unwrap();
    assert!(Book::open(&local).is_err());
    local.observed = Some(NEXT);
    assert!(old.reserve(RIVAL, NEXT, BUDGET, &local).is_err());
}

#[test]
fn a_used_or_dedicated_book_cannot_switch_to_shared_scheduling() {
    let (_dir, mut dedicated) = setup();
    dedicated.root.set_file_name("dedicated");
    dedicated.authority = Some(Pool {
        access: Access::Dedicated,
        ..POOL
    });
    Book::provision(&dedicated).unwrap();
    assert!(Book::open(&dedicated).unwrap().install_schedule().is_err());
    let (_dir, _, mut used, _) = fixture();
    assert!(used.install_schedule().is_err());
}

#[test]
fn even_an_unstarted_cancelled_hold_requires_its_own_confirmed_return() {
    let (_dir, local) = setup();
    let at = local.at;
    let mut book = Book::open(&local).unwrap();
    book.install_schedule().unwrap();
    let mut owner = book.schedule(OWNER).unwrap();
    owner.grant(TICKET, at, BUDGET).unwrap();
    let short = NonZeroU64::new(1).unwrap();
    assert!(book.reserve(OWNER, TICKET, short, &local).is_err());
    let _hold = book.reserve(OWNER, TICKET, BUDGET, &local).unwrap();
    let mut custodian = Authority {
        local,
        evidence: None,
        receipt: None,
        returns: 0,
        lose_reply: false,
    };
    let exit = Exit {
        target: book.target(&TICKET).unwrap(),
        ending: Ending::NeverStarted,
        proof: [9; 32],
    };
    let guess = Receipt {
        exit,
        confirmation: [31; 32],
    };
    let mut other = Book::open(&custodian).unwrap();
    let mut rival = other.schedule(RIVAL).unwrap();
    assert!(rival.cancel(TICKET).is_err());
    let expired = Sample {
        unix_ms: TICKET.ends_ms,
        ..at
    };
    let future = Reservation {
        ends_ms: expired.unix_ms + 15000,
        ..NEXT
    };
    assert!(rival.grant(future, expired, BUDGET).is_err());
    book.schedule(OWNER).unwrap().cancel(TICKET).unwrap();
    drop(book);

    let mut book = Book::open(&custodian).unwrap();
    let mut owner = book.schedule(OWNER).unwrap();
    assert!(owner.acknowledge(TICKET, guess).is_err());
    custodian.evidence = Some(exit);
    book.record_exit(&TICKET, &custodian).unwrap();
    let mut owner = book.schedule(OWNER).unwrap();
    let state = owner.outstanding().unwrap().unwrap();
    assert!(state.cancelled && state.claimed && state.exit_recorded && !state.return_recorded);
    assert!(owner.acknowledge(TICKET, guess).is_err());
    let receipt = book.hand_back(&TICKET, &mut custodian).unwrap();
    let mut owner = book.schedule(OWNER).unwrap();
    assert!(owner.outstanding().unwrap().unwrap().return_recorded);
    assert!(owner.live(at).is_err());
    let mut wrong = receipt;
    wrong.confirmation = [50; 32];
    assert!(owner.acknowledge(TICKET, wrong).is_err());
    assert!(rival.grant(future, expired, BUDGET).is_err());
    owner.acknowledge(TICKET, receipt).unwrap();
    assert!(owner.outstanding().unwrap().is_none());
    rival.grant(future, expired, BUDGET).unwrap();
    owner.acknowledge(TICKET, receipt).unwrap();
    assert!(owner.cancel(TICKET).is_err());
    rival.cancel(future).unwrap();
}

#[test]
fn an_intent_pool_never_allows_direct_booking_or_claim_even_through_an_old_handle() {
    let (_dir, local) = setup();
    let mut book = Book::open(&local).unwrap();
    let mut earlier = Book::open(&local).unwrap();
    book.install_trial_schedule().unwrap();
    assert!(book.install_trial_schedule().is_err());
    assert!(earlier.install_schedule().is_err());
    assert!(
        earlier
            .schedule(OWNER)
            .unwrap()
            .grant(TICKET, local.at, BUDGET)
            .is_err()
    );
    assert!(earlier.reserve(OWNER, TICKET, BUDGET, &local).is_err());
    let pin: String = book
        .db
        .query_row("SELECT pin FROM pool WHERE singleton=1", [], |r| r.get(0))
        .unwrap();
    assert!(pin.starts_with("scheduled-v3:"));
    assert!(decode::<Pool>(&pin).is_err());
    drop(book);
    let reopened = Book::open(&local).unwrap();
    assert!(reopened.outstanding().unwrap().is_none());
    reopened
        .db
        .execute_batch("DROP TABLE trial_intents")
        .unwrap();
    assert!(Book::open(&local).is_err());
    assert!(earlier.schedule(OWNER).is_err());

    let (_dir, local) = setup();
    let mut ordinary = Book::open(&local).unwrap();
    ordinary.install_schedule().unwrap();
    assert!(ordinary.install_trial_schedule().is_err());
    ordinary
        .schedule(OWNER)
        .unwrap()
        .grant(TICKET, local.at, BUDGET)
        .unwrap();
    assert!(ordinary.install_trial_schedule().is_err());
}
