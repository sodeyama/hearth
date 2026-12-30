use super::*;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

const CHILD: &str = "HEARTH_TEST_BOOKING_CHILD";

#[test]
#[ignore = "private helper for the isolated scheduler"]
fn cancel_one_bound_trial_ticket() {
    if std::env::var_os(CHILD).as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(8192)
        .read_to_end(&mut bytes)
        .unwrap();
    assert!(bytes.len() < 8192);
    let (root, r): (PathBuf, Reservation) = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(r.pool.access, POOL.access);
    let slot = Slot {
        outer: None,
        boot: None,
        root,
        pool: r.pool,
        holder: r.holder,
        silent: Arc::default(),
    };
    let b = slot.with(|s| s.outstanding()).unwrap().unwrap();
    assert_eq!(b.target.reservation, r);
    assert!(b.target.unit.is_some() && b.target.attempt.is_some());
    assert!(b.claimed && !b.cancelled && !b.exit_recorded);
    assert!(slot.cancel(r));
    assert!(slot.live(r.ticket).is_none());
    std::process::exit(75);
}

struct Worker(std::process::Child);

impl Drop for Worker {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub(super) fn revoke(slot: &Slot, r: Reservation) {
    assert!(r.holder == slot.holder && r.pool == slot.pool);
    let bytes = serde_json::to_vec(&(&slot.root, r)).unwrap();
    assert!(bytes.len() < 8192);
    let mut child = Worker(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "cancel_one_bound_trial_ticket",
                "--ignored",
                "--test-threads=1",
            ])
            .env_clear()
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    child.0.stdin.take().unwrap().write_all(&bytes).unwrap();
    let limit = Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert_eq!(status.code(), Some(75));
            return;
        }
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_independent_cancellation_fences_even_a_stale_guard() {
    use hearth_core::execution::{Limits, Permit};
    for cancelled in [true, false] {
        let (_dir, mut guard) = setup();
        let slot = Slot {
            outer: None,
            boot: None,
            root: guard.root.clone(),
            pool: POOL,
            holder: OWNER,
            silent: Arc::default(),
        };
        let mut book = Book::open(&slot).unwrap();
        book.install_schedule().unwrap();
        let start = now() - 1000;
        let end = start + 45_000;
        let r = Reservation {
            begins_ms: start,
            ends_ms: end,
            ..TICKET
        };
        assert!(slot.grant(r));
        let hold = book.reserve(OWNER, r, BUDGET, &slot).unwrap();
        let limits = Limits {
            valid_from_ms: start,
            lease_end_ms: end,
            consent_end_ms: end,
            policy_end_ms: end,
            reservation_end_ms: Some(end),
            shutdown_ms: BUDGET,
        };
        let permit = Permit {
            sequence: 1,
            issued_ms: start,
            expires_ms: end,
        };
        let claim = book.bind(hold, [51; 32], limits, permit, &slot).unwrap();
        let prepared = book.prepare(claim, [52; 32]).unwrap();
        guard.at = slot.live(r.ticket).unwrap().1;
        guard.observed = Some(r);
        if cancelled {
            revoke(&slot, r);
        }
        assert_eq!(book.launch(prepared, &mut guard).is_err(), cancelled);
        assert_eq!(guard.observed.is_some(), cancelled);
        assert_eq!(book.outstanding().unwrap(), Some(r));
        let other = Reservation {
            epoch: 3,
            ticket: [3; 16],
            ..r
        };
        assert!(!slot.grant(other));
    }
}
