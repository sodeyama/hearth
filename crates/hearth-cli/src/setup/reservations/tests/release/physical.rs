use super::*;

fn pool() -> Pool {
    let mut physical = [0; 32];
    getrandom::fill(&mut physical).unwrap();
    Pool { physical, ..POOL }
}

fn host(pool: Pool) -> (TempDir, Authority, Book, Hold) {
    let (dir, mut local) = setup();
    local.root = dir.path().join("device");
    local.authority = Some(pool);
    let r = Reservation { pool, ..TICKET };
    local.observed = Some(r);
    Book::provision(&local).unwrap();
    let mut book = Book::open(&local).unwrap();
    book.install_schedule().unwrap();
    book.schedule(OWNER)
        .unwrap()
        .grant(r, local.at, BUDGET)
        .unwrap();
    let hold = book.reserve(OWNER, r, BUDGET, &local).unwrap();
    let auth = Authority {
        local,
        evidence: None,
        receipt: None,
        returns: 0,
        lose_reply: false,
    };
    (dir, auth, book, hold)
}

#[test]
fn a_different_profile_cannot_open_a_second_unit_or_clear_an_unconfirmed_claim() {
    let gpu = pool();
    let (dir, mut auth, mut book, held) = host(gpu);
    let (other, _, mut peer, second) = host(Pool {
        enforcer: [55; 32],
        ..gpu
    });
    let state = dir.path().join("state");
    let other_root = other.path().join("another");
    let r = *held.reservation();
    assert!(book.claim_trial(&state, &second).is_err());
    let claim = book.claim_trial(&state, &held).unwrap();
    assert!(peer.claim_trial(&other_root, &second).is_err());
    assert!(claim.clear(&mut peer).is_err());
    book.schedule(OWNER).unwrap().cancel(r).unwrap();
    assert!(claim.clear(&mut book).is_err());
    auth.evidence = Some(Exit {
        target: book.target(&r).unwrap(),
        ending: Ending::NeverStarted,
        proof: [30; 32],
    });
    book.record_exit(&r, &auth).unwrap();
    assert!(claim.clear(&mut book).is_err());
    let receipt = book.hand_back(&r, &mut auth).unwrap();
    assert!(claim.clear(&mut book).is_err());
    book.schedule(OWNER)
        .unwrap()
        .acknowledge(r, receipt)
        .unwrap();
    drop(book);
    let mut reopened = Book::open(&auth).unwrap();
    claim.clear(&mut reopened).unwrap();
    assert!(claim.clear(&mut reopened).is_err());
    drop(claim);
    let next = peer.claim_trial(&state, &second).unwrap();
    drop(next);
    assert!(peer.claim_trial(&state, &second).is_err());
}

#[test]
fn a_dropped_socket_or_changed_marker_never_clears_the_original_claim() {
    let device = pool();
    let (dir, mut auth, mut book, hold) = host(device);
    let root = dir.path().join("claims");
    let r = *hold.reservation();
    let claim = book.claim_trial(&root, &hold).unwrap();
    auth.evidence = Some(Exit {
        target: book.target(&r).unwrap(),
        ending: Ending::NeverStarted,
        proof: [30; 32],
    });
    book.record_exit(&r, &auth).unwrap();
    let receipt = book.hand_back(&r, &mut auth).unwrap();
    book.schedule(OWNER)
        .unwrap()
        .acknowledge(r, receipt)
        .unwrap();
    for original in [&root, &auth.local.root] {
        let backup = dir.path().join("moved");
        std::fs::rename(original, &backup).unwrap();
        std::fs::create_dir(original).unwrap();
        let name = if original == &root {
            "trial-claims.db"
        } else {
            "reservations.db"
        };
        std::fs::copy(backup.join(name), original.join(name)).unwrap();
        assert!(claim.clear(&mut book).is_err());
        std::fs::rename(original, dir.path().join(format!("copy-{name}"))).unwrap();
        std::fs::rename(backup, original).unwrap();
    }
    let state = Connection::open(root.join("trial-claims.db")).unwrap();
    assert_eq!(
        state
            .execute("UPDATE trial_claims SET serial='changed'", [])
            .unwrap(),
        1
    );
    assert!(claim.clear(&mut book).is_err());
    drop(claim);
    let (_other, _, mut peer, new) = host(device);
    assert!(peer.claim_trial(&root, &new).is_err());
    let (_independent, _, mut another, elsewhere) = host(pool());
    let _guard = another.claim_trial(&root, &elsewhere).unwrap();
}

#[test]
fn a_separate_process_competes_for_the_same_physical_pool() {
    const CHILD: &str = "HEARTH_TEST_PHYSICAL_CLAIM";
    if let Ok(pin) = std::env::var(CHILD) {
        let gpu = Pool {
            physical: hex::decode(pin).unwrap().try_into().unwrap(),
            ..POOL
        };
        let (dir, _, mut peer, next) = host(gpu);
        let attempt = peer.claim_trial(&dir.path().join("other-root"), &next);
        let status = match attempt {
            Ok(_) => 76,
            Err(Fault::Conflict) => 77,
            _ => panic!("unexpected claim error"),
        };
        drop(attempt);
        drop(peer);
        dir.close().unwrap();
        std::process::exit(status);
    }
    let gpu = pool();
    let run = || {
        std::process::Command::new(std::env::current_exe().unwrap())
            .arg("a_separate_process_competes_for_the_same_physical_pool")
            .env_clear()
            .env(CHILD, hex::encode(gpu.physical))
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .code()
    };
    let (dir, _, mut book, hold) = host(gpu);
    let state = dir.path().join("shared");
    assert_eq!(run(), Some(76));
    let marker = book.claim_trial(&state, &hold).unwrap();
    assert_eq!(run(), Some(77));
    drop(marker);
    assert!(book.claim_trial(&state, &hold).is_err());
}
