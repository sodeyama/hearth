use super::*;

#[cfg(target_os = "linux")]
mod physical;
mod schedule;
mod usage;

struct Authority {
    local: Local,
    evidence: Option<Exit>,
    receipt: Option<Receipt>,
    returns: u32,
    lose_reply: bool,
}

impl Enforcer for Authority {
    fn host_directory(&self) -> &Path {
        self.local.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.local.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        self.local.live(ticket)
    }
}

impl Custodian for Authority {
    fn verified_exit(&self, _: &Target) -> Option<Exit> {
        self.evidence
    }
    fn previous_receipt(&self, _: Id) -> Option<Receipt> {
        self.receipt
    }
    fn quarantine(&self, _: Id) -> Option<Reservation> {
        self.local.observed
    }
    fn return_exact(&mut self, exit: &Exit) -> Option<Receipt> {
        self.returns += 1;
        assert_eq!(self.local.observed.take(), Some(exit.target.reservation));
        assert_eq!(Some(*exit), self.evidence);
        self.receipt = Some(Receipt {
            exit: *exit,
            confirmation: [31; 32],
        });
        if self.lose_reply { None } else { self.receipt }
    }
}

fn fixture() -> (TempDir, Authority, Book, Exit) {
    let (dir, local) = setup();
    let mut book = Book::open(&local).unwrap();
    let _hold = book.reserve(OWNER, TICKET, BUDGET, &local).unwrap();
    let target = book.target(&TICKET).unwrap();
    let source = Authority {
        local,
        evidence: None,
        receipt: None,
        returns: 0,
        lose_reply: false,
    };
    (
        dir,
        source,
        book,
        Exit {
            target,
            ending: Ending::NeverStarted,
            proof: [30; 32],
        },
    )
}

#[test]
fn uncertain_exit_or_return_never_releases_a_pool() {
    let (_dir, mut auth, mut book, proof) = fixture();
    let other = Reservation {
        holder: Holder {
            owner: [42; 32],
            ..OWNER
        },
        ..TICKET
    };
    let different = Exit {
        target: Target {
            reservation: other,
            ..proof.target
        },
        ..proof
    };
    for wrong in [
        None,
        Some(different),
        Some(Exit {
            proof: [0; 32],
            ..proof
        }),
        Some(Exit {
            ending: Ending::Reaped,
            ..proof
        }),
    ] {
        auth.evidence = wrong;
        assert!(book.record_exit(&TICKET, &auth).is_err());
        assert!(book.hand_back(&TICKET, &mut auth).is_err());
        assert_eq!(book.outstanding().unwrap(), Some(TICKET));
    }
    auth.evidence = Some(proof);
    assert!(book.record_exit(&other, &auth).is_err());
    assert_eq!(book.record_exit(&TICKET, &auth).unwrap(), proof);
    for wrong in [None, Some(other)] {
        auth.local.observed = wrong;
        assert!(book.hand_back(&TICKET, &mut auth).is_err());
    }
    auth.local.observed = Some(TICKET);
    auth.receipt = Some(Receipt {
        exit: different,
        confirmation: [40; 32],
    });
    assert!(book.hand_back(&TICKET, &mut auth).is_err());
    auth.receipt = None;
    auth.local.authority = None;
    assert!(book.hand_back(&TICKET, &mut auth).is_err());
    assert_eq!(auth.returns, 0);
    auth.local.authority = Some(POOL);
    assert!(book.hand_back(&TICKET, &mut auth).is_ok());
    assert_eq!(auth.returns, 1);
}

#[test]
fn a_lost_handback_survives_restart_and_does_not_touch_the_next_tenant() {
    let (_dir, mut auth, mut book, proof) = fixture();
    auth.evidence = Some(proof);
    book.record_exit(&TICKET, &auth).unwrap();
    auth.lose_reply = true;
    assert!(book.hand_back(&TICKET, &mut auth).is_err());
    drop(book);
    let mut reopened = Book::open(&auth).unwrap();
    assert_eq!(reopened.outstanding().unwrap(), Some(TICKET));
    let next = Reservation {
        epoch: 3,
        ticket: [32; 16],
        ..TICKET
    };
    auth.local.observed = Some(next);
    assert!(reopened.reserve(OWNER, next, BUDGET, &auth).is_err());
    let receipt = reopened.hand_back(&TICKET, &mut auth).unwrap();
    assert_eq!(Some(receipt), auth.receipt.take());
    assert_eq!(reopened.outstanding().unwrap(), None);
    for wrong in [
        TICKET,
        Reservation { epoch: 3, ..TICKET },
        Reservation { epoch: 1, ..next },
        Reservation { epoch: 2, ..next },
    ] {
        auth.local.observed = Some(wrong);
        assert!(reopened.reserve(OWNER, wrong, BUDGET, &auth).is_err());
    }
    auth.local.observed = Some(next);
    reopened.reserve(OWNER, next, BUDGET, &auth).unwrap();
    assert_eq!(reopened.hand_back(&TICKET, &mut auth).unwrap(), receipt);
    assert_eq!(reopened.outstanding().unwrap(), Some(next));
    assert_eq!(auth.returns, 1);
}
