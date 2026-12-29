use super::*;
use hearth_core::execution::{Limits, Permit};
use std::{
    num::NonZeroU64,
    process::{Child, Command},
    sync::{Mutex, mpsc},
};

fn sample() -> Sample {
    Sample {
        unix_ms: 100_000,
        monotonic_ms: 1000,
        error_ms: 0,
        wake_generation: 1,
    }
}

fn active(remaining: i64) -> Window {
    let end = 101_000 + remaining;
    let limits = Limits {
        valid_from_ms: 99_000,
        lease_end_ms: end,
        consent_end_ms: end,
        policy_end_ms: end,
        reservation_end_ms: Some(end),
        shutdown_ms: NonZeroU64::new(1000).unwrap(),
    };
    let permit = Permit {
        sequence: 1,
        issued_ms: 99_000,
        expires_ms: end,
    };
    let mut window = Window::new(limits, permit, sample()).unwrap();
    assert!(window.start(sample()));
    window
}

const TIMING: Timing = Timing {
    interval: Duration::from_millis(5),
    confirm_within: Duration::from_millis(150),
};

fn reading() -> Option<Reading> {
    Some(Reading {
        sample: sample(),
        taken: Instant::now(),
        observation: Observation::Valid,
    })
}

struct Mock {
    exit: Option<bool>,
    confirm: bool,
    tx: mpsc::Sender<()>,
}

impl Unit for Mock {
    fn try_exit(&mut self) -> io::Result<Option<bool>> {
        Ok(self.exit)
    }
    fn interrupt(&mut self) -> io::Result<()> {
        if self.confirm {
            self.exit = Some(false);
        }
        let _ = self.tx.send(());
        Ok(())
    }
}

fn mock() -> (Mock, mpsc::Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    (
        Mock {
            tx,
            exit: None,
            confirm: true,
        },
        rx,
    )
}

#[test]
fn recheck_after_exit_even_when_the_unit_returned_success() {
    for (ok, last, expected) in [
        (true, Observation::Valid, Outcome::Completed),
        (false, Observation::Valid, Outcome::Failed),
        (true, Observation::Finish, Outcome::Completed),
        (true, Observation::GuardLost, Outcome::Interrupted),
        (true, Observation::Veto, Outcome::Interrupted),
        (true, Observation::ReservationUnknown, Outcome::Interrupted),
    ] {
        let (mut unit, _) = mock();
        unit.exit = Some(ok);
        let mut state = Observation::Valid;
        let clock = move || {
            let observation = std::mem::replace(&mut state, last);
            Some(Reading {
                observation,
                ..reading()?
            })
        };
        let handle = watch(unit, active(5000), clock, TIMING).unwrap();
        let control = handle.control();
        assert_eq!(handle.wait(), expected);
        assert!(!control.interrupt());
    }
}

#[test]
fn losing_the_caller_or_the_clock_interrupts_without_a_join() {
    for lost in [false, true] {
        let (unit, rx) = mock();
        let handle = watch(
            unit,
            active(5000),
            move || if lost { None } else { reading() },
            TIMING,
        )
        .unwrap();
        if lost {
            assert_eq!(handle.wait(), Outcome::Interrupted)
        } else {
            drop(handle)
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }
}

#[test]
fn observation_and_confirmation_must_fit_the_shutdown_budget() {
    let w = active(10_000);
    for (poll, confirmation, valid) in [
        (0, 250, false),
        (10, 0, false),
        (10, 989, true),
        (10, 990, false),
        (10, 991, false),
        (u64::MAX, 1, false),
    ] {
        let t = Timing {
            interval: Duration::from_millis(poll),
            confirm_within: Duration::from_millis(confirmation),
        };
        assert_eq!(t.fits(&w), valid);
    }
}

#[test]
fn failure_to_observe_exit_cannot_prove_stoppage() {
    let (mut unit, rx) = mock();
    unit.confirm = false;
    let guard = watch(unit, active(5000), reading, TIMING).unwrap();
    let handle = guard.control();
    handle.finish();
    assert!(rx.try_recv().is_err());
    handle.interrupt();
    handle.finish();
    rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(guard.wait(), Outcome::Unconfirmed);
}

#[test]
fn an_unwinding_guard_interrupts_and_retains_uncertainty() {
    let (unit, rx) = mock();
    let guard = watch(unit, active(5000), || panic!("lost observer"), TIMING).unwrap();
    let control = guard.control();
    assert_eq!(guard.wait(), Outcome::Unconfirmed);
    assert!(!control.interrupt());
    rx.recv_timeout(Duration::from_secs(1)).unwrap();
}

struct Sleeper(Child);

impl Sleeper {
    fn spawn() -> Self {
        Self(Command::new("/bin/sleep").arg("6").spawn().unwrap())
    }
}

impl Unit for Sleeper {
    fn try_exit(&mut self) -> io::Result<Option<bool>> {
        Ok(self.0.try_wait()?.map(|exit| exit.success()))
    }
    fn interrupt(&mut self) -> io::Result<()> {
        self.0.kill()
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_stalled_caller_and_a_frozen_sample_do_not_extend_the_timer() {
    let mut other = Sleeper::spawn();
    let database = Mutex::new(());
    let _busy = database.lock().unwrap();
    let guard = watch(Sleeper::spawn(), active(45), reading, TIMING).unwrap();
    let start = Instant::now();
    while !guard.finished() && start.elapsed() < Duration::from_secs(2) {
        thread::sleep(Duration::from_millis(5))
    }
    assert!(guard.finished());
    assert_eq!(guard.wait(), Outcome::Interrupted);
    assert_eq!(other.try_exit().unwrap(), None);
}
