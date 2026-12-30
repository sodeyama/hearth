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

#[test]
fn aliases_and_new_profiles_contend_for_one_physical_slot() {
    let (_dir, local) = setup();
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
    let barrier = std::sync::Barrier::new(2);
    let wins = std::thread::scope(|scope| {
        let launch = |profile: &Local| {
            let opened = Book::open(profile);
            barrier.wait();
            let mut book = opened.unwrap();
            let ticket = profile.observed.unwrap();
            book.reserve(ticket.holder, ticket, BUDGET, profile).is_ok()
        };
        let local_ref = &local;
        let a = scope.spawn(move || launch(local_ref));
        let b = launch(&second);
        u32::from(a.join().unwrap()) + u32::from(b)
    });
    assert_eq!(wins, 1);
    second.at.unix_ms += 500_000;
    let next = Reservation {
        ticket: [24; 16],
        epoch: 4,
        ends_ms: 800_000,
        ..newer
    };
    second.observed = Some(next);
    let mut book = Book::open(&second).unwrap();
    let prior = book.outstanding().unwrap().unwrap();
    assert!(prior == TICKET || prior == newer);
    assert!(book.reserve(next.holder, next, BUDGET, &second).is_err());
    assert_eq!(book.outstanding().unwrap(), Some(prior));
}
