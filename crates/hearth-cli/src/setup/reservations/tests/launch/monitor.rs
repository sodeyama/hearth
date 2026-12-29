use super::*;
use std::{cell::Cell, rc::Rc};

struct Probe {
    local: Local,
    fault: Rc<Cell<Option<u8>>>,
    other: PathBuf,
}

impl Enforcer for Probe {
    fn host_directory(&self) -> &Path {
        if self.fault.get() == Some(7) {
            &self.other
        } else {
            self.local.host_directory()
        }
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        if self.fault.get() == Some(6) {
            None
        } else {
            self.local.exclusive_pool()
        }
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        self.local.live(ticket)
    }
}

impl BoundSource for Probe {
    fn assigned(&self) -> Option<(Target, Sample)> {
        let mut at = self.local.at;
        let mut target = Target {
            reservation: self.local.observed?,
            attempt: Some(REQUEST),
            unit: Some(RUNTIME),
        };
        match self.fault.get() {
            Some(0) => target.attempt = None,
            Some(1) => target.unit = None,
            Some(2) => target.attempt = Some([101; 32]),
            Some(3) => target.unit = Some([102; 32]),
            Some(4) => return None,
            Some(5) => target.reservation.epoch += 1,
            Some(8) => at.wake_generation += 1,
            _ => {}
        }
        Some((target, at))
    }
}

const MONITORED: Reservation = Reservation {
    ends_ms: 140_000,
    ..TICKET
};

fn start() -> (TempDir, Local, Book, Prepared, Probe) {
    let (dir, mut local) = setup();
    local.observed = Some(MONITORED);
    let mut book = Book::open(&local).unwrap();
    let hold = book.reserve(OWNER, MONITORED, BUDGET, &local).unwrap();
    let limits = Limits {
        lease_end_ms: MONITORED.ends_ms,
        policy_end_ms: MONITORED.ends_ms,
        consent_end_ms: MONITORED.ends_ms,
        reservation_end_ms: Some(MONITORED.ends_ms),
        ..LIMITS
    };
    let permit = Permit {
        expires_ms: MONITORED.ends_ms,
        ..GRANT
    };
    let claim = book.bind(hold, REQUEST, limits, permit, &local).unwrap();
    let prepared = book.prepare(claim, RUNTIME).unwrap();
    let probe = Probe {
        local: local.clone(),
        fault: Rc::default(),
        other: dir.path().to_owned(),
    };
    (dir, local, book, prepared, probe)
}

#[test]
fn no_reservation_only_reply_can_monitor_a_bound_unit() {
    for refresh in [false, true] {
        for change in 0..9 {
            let (_dir, mut local, mut book, mut prepared, probe) = start();
            let signal = probe.fault.clone();
            if refresh {
                let mut watch = prepared.monitor(&book, probe, BUDGET).unwrap();
                signal.set(Some(change));
                assert!(watch.refresh().is_err());
                signal.set(None);
                assert!(watch.refresh().is_err());
            } else {
                signal.set(Some(change));
                assert!(prepared.monitor(&book, probe, BUDGET).is_err());
            }
            assert!(book.launch(prepared, &mut local).is_err());
            assert_eq!(local.observed, Some(MONITORED));
            assert_eq!(book.outstanding().unwrap(), Some(MONITORED));
        }
    }
}

#[test]
fn losing_the_observer_before_launch_leaves_the_reservation_held() {
    for live in [false, true] {
        let (_dir, mut local, mut book, mut prepared, probe) = start();
        let original = Rc::downgrade(&probe.fault);
        let mut feed = prepared.monitor(&book, probe, BUDGET).unwrap();
        assert_eq!(original.strong_count(), 1);
        feed.refresh().unwrap();
        let keep = live.then_some(feed);
        assert_eq!(book.launch(prepared, &mut local).is_ok(), live);
        drop(keep);
        assert!(original.upgrade().is_none());
        assert_eq!(book.outstanding().unwrap(), Some(MONITORED));
    }
}
