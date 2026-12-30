use super::*;
mod monitor;
mod schedule;
use hearth_core::execution::{Limits, Permit, Window};

const REQUEST: Fingerprint = [41; 32];
const RUNTIME: Fingerprint = [42; 32];
const LIMITS: Limits = Limits {
    valid_from_ms: TICKET.begins_ms,
    lease_end_ms: TICKET.ends_ms,
    policy_end_ms: TICKET.ends_ms,
    consent_end_ms: TICKET.ends_ms,
    reservation_end_ms: Some(TICKET.ends_ms),
    shutdown_ms: BUDGET,
};
const GRANT: Permit = Permit {
    sequence: 1,
    issued_ms: TICKET.begins_ms,
    expires_ms: TICKET.ends_ms,
};

impl Guard for Local {
    type Running = Target;

    fn start_guarded(&mut self, target: Target, mut window: Window) -> Result<Target> {
        if !window.start(self.at) {
            return Err(Fault::Unavailable);
        }
        self.observed = None;
        Ok(target)
    }
}

fn reserve(local: &Local) -> (Book, Hold) {
    let mut book = Book::open(local).unwrap();
    let hold = book.reserve(OWNER, TICKET, BUDGET, local).unwrap();
    (book, hold)
}

#[test]
fn a_bound_unit_is_persistent_before_the_guard_can_start() {
    let (_dir, mut local) = setup();
    let (mut book, hold) = reserve(&local);
    let claim = book.bind(hold, REQUEST, LIMITS, GRANT, &local).unwrap();
    let prepared = book.prepare(claim, RUNTIME).unwrap();
    let another = Book::open(&local).unwrap();
    let expected = Target {
        reservation: TICKET,
        attempt: Some(REQUEST),
        unit: Some(RUNTIME),
    };
    assert_eq!(another.target(&TICKET).unwrap(), expected);
    let running = book.launch(prepared, &mut local).unwrap();
    assert_eq!(running, expected);
    drop(book);
    assert_eq!(another.outstanding().unwrap(), Some(TICKET));
    assert!(local.observed.is_none());
}

#[test]
fn an_old_or_uncertain_reservation_is_unusable_before_both_boundaries() {
    for later in [false, true] {
        for reason in 0..6 {
            let (_dir, mut local) = setup();
            let (mut book, hold) = reserve(&local);
            let change = |worker: &mut Local| match reason {
                0 => worker.observed = None,
                1 => {
                    worker.observed = Some(Reservation {
                        holder: Holder {
                            generation: 2,
                            ..OWNER
                        },
                        ..TICKET
                    })
                }
                2 => worker.at.wake_generation += 1,
                3 => {
                    worker.at.monotonic_ms += 1;
                    worker.at.unix_ms += 1
                }
                4 => worker.authority = None,
                _ => {
                    worker.observed = Some(Reservation {
                        ends_ms: TICKET.ends_ms + 1,
                        ..TICKET
                    })
                }
            };
            if later {
                let claim = book.bind(hold, REQUEST, LIMITS, GRANT, &local).unwrap();
                let prepared = book.prepare(claim, RUNTIME).unwrap();
                change(&mut local);
                let before = local.observed;
                assert!(book.launch(prepared, &mut local).is_err());
                assert_eq!(before, local.observed);
            } else {
                change(&mut local);
                assert!(book.bind(hold, REQUEST, LIMITS, GRANT, &local).is_err());
            }
            assert_eq!(book.outstanding().unwrap(), Some(TICKET));
        }
    }
}

#[test]
fn an_attempt_cannot_outlive_the_local_budget_or_the_held_slot() {
    for invalid in [
        Limits {
            reservation_end_ms: None,
            ..LIMITS
        },
        Limits {
            valid_from_ms: TICKET.begins_ms - 1,
            ..LIMITS
        },
        Limits {
            lease_end_ms: TICKET.ends_ms + 1,
            ..LIMITS
        },
        Limits {
            shutdown_ms: NonZeroU64::MIN,
            ..LIMITS
        },
    ] {
        let (_dir, local) = setup();
        let (mut book, hold) = reserve(&local);
        assert!(book.bind(hold, REQUEST, invalid, GRANT, &local).is_err());
        assert!(book.target(&TICKET).unwrap().attempt.is_none());
    }
}
