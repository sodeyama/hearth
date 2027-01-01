use super::*;
use std::path::PathBuf;
use tempfile::{TempDir, tempdir};
mod conditions;
mod launch;
mod pilot;
mod release;
mod ticket;

#[derive(Clone)]
struct Local {
    root: PathBuf,
    authority: Option<Pool>,
    at: Sample,
    observed: Option<Reservation>,
}

impl Enforcer for Local {
    fn host_directory(&self) -> &Path {
        &self.root
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.authority
    }
    fn live(&self, _: Id) -> Option<(Reservation, Sample)> {
        self.observed.map(|ticket| (ticket, self.at))
    }
}

const BUDGET: NonZeroU64 = NonZeroU64::new(7000).unwrap();
const OWNER: Holder = Holder {
    owner: [10; 32],
    device: [11; 16],
    generation: 1,
    instance: [12; 16],
};
const POOL: Pool = Pool {
    physical: [13; 32],
    enforcer: [14; 32],
    access: Access::Shared { arbiter: [15; 32] },
};
pub(super) const TICKET: Reservation = Reservation {
    pool: POOL,
    holder: OWNER,
    ticket: [16; 16],
    epoch: 2,
    begins_ms: 99_500,
    ends_ms: 107_501,
};

fn setup() -> (TempDir, Local) {
    let dir = tempdir().unwrap();
    let local = Local {
        root: dir.path().join("authority"),
        authority: Some(POOL),
        observed: Some(TICKET),
        at: Sample {
            unix_ms: 100_000,
            monotonic_ms: 500,
            error_ms: 500,
            wake_generation: 1,
        },
    };
    Book::provision(&local).unwrap();
    (dir, local)
}

#[test]
fn a_booking_does_not_substitute_for_pinned_exclusion() {
    let (_dir, mut local) = setup();
    assert!(Book::provision(&local).is_err());
    for pin in [
        None,
        Some(Pool {
            physical: [21; 32],
            ..POOL
        }),
        Some(Pool {
            enforcer: [22; 32],
            ..POOL
        }),
        Some(Pool {
            access: Access::Dedicated,
            ..POOL
        }),
        Some(Pool {
            access: Access::Shared { arbiter: [23; 32] },
            ..POOL
        }),
    ] {
        local.authority = pin;
        assert!(Book::open(&local).is_err());
    }
    local.authority = Some(POOL);
    let mut book = Book::open(&local).unwrap();
    local.authority = None;
    assert!(book.reserve(OWNER, TICKET, BUDGET, &local).is_err());
    local.root = local.root.with_file_name("dedicated");
    assert!(Book::provision(&local).is_err());
    let dedicated = Pool {
        access: Access::Dedicated,
        ..POOL
    };
    local.authority = Some(dedicated);
    local.observed = Some(Reservation {
        pool: dedicated,
        ..TICKET
    });
    assert!(Book::open(&local).is_err());
    Book::provision(&local).unwrap();
    Book::open(&local)
        .unwrap()
        .reserve(OWNER, local.observed.unwrap(), BUDGET, &local)
        .unwrap();
}

#[test]
fn an_expired_or_mismatched_ticket_never_acquires_a_hold() {
    let (_dir, mut local) = setup();
    let mut book = Book::open(&local).unwrap();
    for wrong in [
        None,
        Some(Reservation { epoch: 3, ..TICKET }),
        Some(Reservation {
            ticket: [20; 16],
            ..TICKET
        }),
        Some(Reservation {
            pool: Pool {
                physical: [20; 32],
                ..POOL
            },
            ..TICKET
        }),
        Some(Reservation {
            holder: Holder {
                owner: [20; 32],
                ..OWNER
            },
            ..TICKET
        }),
        Some(Reservation {
            holder: Holder {
                instance: [20; 16],
                ..OWNER
            },
            ..TICKET
        }),
        Some(Reservation {
            holder: Holder {
                device: [20; 16],
                ..OWNER
            },
            ..TICKET
        }),
        Some(Reservation {
            holder: Holder {
                generation: 2,
                ..OWNER
            },
            ..TICKET
        }),
        Some(Reservation {
            ends_ms: 120_000,
            ..TICKET
        }),
    ] {
        local.observed = wrong;
        assert!(book.reserve(OWNER, TICKET, BUDGET, &local).is_err());
    }
    for bad in [
        Reservation {
            begins_ms: 99_501,
            ..TICKET
        },
        Reservation {
            ends_ms: 107_500,
            ..TICKET
        },
        Reservation {
            holder: Holder {
                generation: 2,
                ..OWNER
            },
            ..TICKET
        },
        Reservation {
            pool: Pool {
                physical: [20; 32],
                ..POOL
            },
            ..TICKET
        },
        Reservation { epoch: 0, ..TICKET },
    ] {
        local.observed = Some(bad);
        assert!(book.reserve(OWNER, bad, BUDGET, &local).is_err());
    }
    local.observed = Some(TICKET);
    assert!(
        book.reserve(OWNER, TICKET, NonZeroU64::MAX, &local)
            .is_err()
    );
    assert!(book.outstanding().unwrap().is_none());
    let hold = book.reserve(OWNER, TICKET, BUDGET, &local).unwrap();
    assert_eq!(hold.reservation(), &TICKET);
    assert_eq!(hold.first_sample(), local.at);
    assert_eq!(hold.shutdown_ms(), BUDGET);
}

fn other_profile(local: &Local) -> Local {
    let mut second = local.clone();
    let newer = Reservation {
        epoch: 3,
        ticket: [20; 16],
        holder: Holder {
            instance: [21; 16],
            device: [22; 16],
            ..OWNER
        },
        ..TICKET
    };
    second.observed = Some(newer);
    second
}

fn compete(a: &Local, b: &Local) -> (Result<Reservation>, Result<Reservation>) {
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let launch = |profile: &Local| {
            let opened = Book::open(profile);
            barrier.wait();
            let mut book = opened.unwrap();
            let r = profile.observed.unwrap();
            book.reserve(r.holder, r, BUDGET, profile)
                .map(|hold| *hold.reservation())
        };
        let first = scope.spawn(move || launch(a));
        let other = launch(b);
        (first.join().unwrap(), other)
    })
}

fn claim_after_rollback(local: &Local) -> Reservation {
    let mut book = Book::open(local).unwrap();
    assert_eq!(book.outstanding().unwrap(), None);
    assert!(
        !book
            .db
            .prepare("SELECT 1 FROM holds")
            .unwrap()
            .exists([])
            .unwrap()
    );
    let ticket = local.observed.unwrap();
    *book
        .reserve(ticket.holder, ticket, BUDGET, local)
        .unwrap()
        .reservation()
}

#[test]
fn aliases_and_new_profiles_contend_for_one_physical_slot() {
    let (_dir, local) = setup();
    let mut second = other_profile(&local);
    let newer = second.observed.unwrap();
    let prior = match compete(&local, &second) {
        (Ok(actual), Err(Fault::Conflict | Fault::Unavailable)) => {
            assert_eq!(actual, TICKET);
            actual
        }
        (Err(Fault::Conflict | Fault::Unavailable), Ok(actual)) => {
            assert_eq!(actual, newer);
            actual
        }
        (Err(Fault::Unavailable), Err(Fault::Unavailable)) => claim_after_rollback(&local),
        other => panic!("unexpected outcomes: {other:?}"),
    };
    second.at.unix_ms += 500_000;
    let next = Reservation {
        ticket: [24; 16],
        epoch: 4,
        ends_ms: 800_000,
        ..newer
    };
    second.observed = Some(next);
    let mut book = Book::open(&second).unwrap();
    assert_eq!(book.outstanding().unwrap(), Some(prior));
    assert!(book.reserve(next.holder, next, BUDGET, &second).is_err());
    assert_eq!(book.outstanding().unwrap(), Some(prior));
}

#[test]
fn a_reader_can_prevent_both_claims_from_committing_without_occupying_the_slot() {
    let (_dir, local) = setup();
    let second = other_profile(&local);
    let mut reader = Book::open(&local).unwrap();
    let transaction = reader.db.transaction().unwrap();
    let occupied = || {
        transaction
            .prepare("SELECT 1 FROM holds")
            .unwrap()
            .exists([])
            .unwrap()
    };
    assert!(!occupied());
    assert_eq!(
        compete(&local, &second),
        (Err(Fault::Unavailable), Err(Fault::Unavailable))
    );
    assert!(!occupied());
    transaction.commit().unwrap();
    drop(reader);
    let winner = claim_after_rollback(&second);
    assert_eq!(winner, second.observed.unwrap());
    let mut book = Book::open(&local).unwrap();
    assert!(matches!(
        book.reserve(OWNER, TICKET, BUDGET, &local),
        Err(Fault::Conflict)
    ));
    assert_eq!(book.outstanding().unwrap(), Some(winner));
}

#[test]
fn an_inflight_claim_excludes_another_profile_and_commits_once() {
    struct During<'a> {
        first: &'a Local,
        second: &'a Local,
        contender: std::cell::RefCell<Book>,
        attempted: std::cell::Cell<bool>,
    }
    impl Enforcer for During<'_> {
        fn host_directory(&self) -> &Path {
            self.first.host_directory()
        }

        fn exclusive_pool(&self) -> Option<Pool> {
            self.first.exclusive_pool()
        }

        fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
            assert!(!self.attempted.replace(true));
            let r = self.second.observed.unwrap();
            let attempt = self
                .contender
                .borrow_mut()
                .reserve(r.holder, r, BUDGET, self.second);
            assert!(matches!(attempt, Err(Fault::Unavailable)));
            self.first.live(ticket)
        }
    }

    for reverse in [false, true] {
        let (_dir, a) = setup();
        let b = other_profile(&a);
        let (first, second) = if reverse { (&b, &a) } else { (&a, &b) };
        let source = During {
            first,
            second,
            contender: std::cell::RefCell::new(Book::open(second).unwrap()),
            attempted: std::cell::Cell::new(false),
        };
        let r = first.observed.unwrap();
        let mut book = Book::open(first).unwrap();
        let held = book.reserve(r.holder, r, BUDGET, &source).unwrap();
        assert!(source.attempted.get());
        assert_eq!(*held.reservation(), r);
        drop(book);
        let mut reopened = Book::open(second).unwrap();
        assert_eq!(reopened.outstanding().unwrap(), Some(r));
        let other = second.observed.unwrap();
        assert!(matches!(
            reopened.reserve(other.holder, other, BUDGET, second),
            Err(Fault::Conflict)
        ));
        assert_eq!(reopened.outstanding().unwrap(), Some(r));
    }
}
