mod sampler;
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

fn prepared(remaining: i64) -> Window {
    prepared_expiries(remaining, remaining)
}

fn prepared_expiries(remaining: i64, permit_remaining: i64) -> Window {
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
        expires_ms: 101_000 + permit_remaining,
    };
    Window::new(limits, permit, sample()).unwrap()
}

fn active(remaining: i64) -> Window {
    let mut window = prepared(remaining);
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
fn only_an_exit_observed_strictly_before_the_confirmation_limit_is_timely() {
    for already_exited in [false, true] {
        for (ms, expected) in [
            (149, Outcome::Interrupted),
            (150, Outcome::Unconfirmed),
            (151, Outcome::Unconfirmed),
        ] {
            let (mut unit, killed) = mock();
            unit.exit = already_exited.then_some(true);
            let scans = std::cell::Cell::new(0);
            let clock = || {
                let n = scans.get();
                scans.set(n + 1);
                if n == 0 && !already_exited {
                    Duration::ZERO
                } else {
                    Duration::from_millis(ms)
                }
            };
            let mut sent = false;
            assert_eq!(
                interrupt_and_confirm(&mut unit, TIMING, clock, &mut sent),
                expected
            );
            assert_eq!(sent, !already_exited);
            assert_eq!(killed.try_recv().is_ok(), !already_exited);
        }
    }
    let (mut unit, killed) = mock();
    assert_eq!(
        interrupt_and_confirm(&mut unit, TIMING, || TIMING.confirm_within, &mut false),
        Outcome::Unconfirmed
    );
    assert!(killed.try_recv().is_ok());
}

#[test]
fn a_confirmed_interrupt_records_only_a_loss_consumed_by_the_guard() {
    for (reason, exited, expected) in [
        (Observation::ReservationLost, false, true),
        (Observation::ReservationLost, true, false),
        (Observation::ReservationUnknown, false, false),
        (Observation::GuardLost, false, false),
        (Observation::Veto, false, false),
    ] {
        let (mut unit, _) = mock();
        let mut initial = true;
        let clock = move || {
            let observation = if std::mem::take(&mut initial) {
                Observation::Valid
            } else {
                reason
            };
            Some(Reading {
                observation,
                ..reading()?
            })
        };
        if exited {
            unit.exit = Some(true)
        }
        let h = watch(unit, active(5000), clock, TIMING).unwrap();
        let control = h.control();
        assert_eq!(h.wait(), Outcome::Interrupted);
        assert_eq!(control.reservation_stop().is_some(), expected);
    }
}

#[test]
fn an_unsent_or_unconfirmed_interrupt_is_not_a_reservation_stop() {
    struct Refused(bool);
    impl Unit for Refused {
        fn try_exit(&mut self) -> io::Result<Option<bool>> {
            Ok(self.0.then_some(false))
        }
        fn interrupt(&mut self) -> io::Result<()> {
            self.0 = true;
            Err(io::Error::other("not delivered"))
        }
    }
    fn trial(unit: impl Unit, expected: Outcome) {
        let mut first = true;
        let clock = move || {
            if std::mem::take(&mut first) {
                return reading();
            }
            Some(Reading {
                observation: Observation::ReservationLost,
                ..reading()?
            })
        };
        let h = watch(unit, active(5000), clock, TIMING).unwrap();
        let control = h.control();
        assert_eq!(h.wait(), expected);
        assert!(control.reservation_stop().is_none());
    }
    trial(Refused(false), Outcome::Interrupted);
    let (mut unit, _) = mock();
    unit.confirm = false;
    trial(unit, Outcome::Unconfirmed);
}

#[test]
fn an_in_flight_read_cannot_replace_an_owner_stop() {
    let (send, recv) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    let mut first = true;
    let clock = move || {
        if std::mem::take(&mut first) {
            return reading();
        }
        send.send(()).ok()?;
        wait.recv_timeout(Duration::from_secs(1)).ok()?;
        Some(Reading {
            observation: Observation::ReservationLost,
            ..reading()?
        })
    };
    let h = watch(mock().0, active(5000), clock, TIMING).unwrap();
    let control = h.control();
    recv.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(control.interrupt());
    go.send(()).unwrap();
    assert_eq!(h.wait(), Outcome::Interrupted);
    assert!(control.reservation_stop().is_none());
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

fn monitored(ms: u64) -> (Window, hearth_core::execution::ReservationFeed) {
    let mut w = prepared(10000);
    let feed = w
        .monitor_reservation(sample(), NonZeroU64::new(ms).unwrap())
        .unwrap();
    assert!(w.start(sample()));
    (w, feed)
}

#[test]
fn silence_and_exit_must_fit_together() {
    for (ms, valid) in [(844, true), (845, false), (846, false)] {
        let (w, _feed) = monitored(ms);
        assert_eq!(TIMING.fits(&w), valid);
    }
}

#[test]
fn an_unchanged_observation_cannot_move_the_monotonic_timer() {
    let (mut w, mut feed) = monitored(600);
    let mut limits = Boundaries::default();
    let first = reading().unwrap();
    let saved = w.observation_deadline().unwrap();
    assert!(saved <= first.taken + Duration::from_millis(600));
    let initial = limits.cutoff(&mut w, first, RUN).unwrap();
    assert_eq!(initial, saved);
    assert!(feed.refresh(sample()));
    assert_eq!(
        limits.cutoff(&mut w, reading().unwrap(), RUN),
        Some(initial)
    );
    let mut next = reading().unwrap();
    next.sample.monotonic_ms += 10;
    next.sample.unix_ms += 10;
    assert!(feed.refresh(next.sample));
    let bound = limits.cutoff(&mut w, next, RUN).unwrap();
    assert!(bound <= initial + Duration::from_millis(10));
    limits.reservation = Some((1610, Instant::now()));
    let mut last = reading().unwrap();
    last.sample.monotonic_ms += 20;
    last.sample.unix_ms += 20;
    assert!(feed.refresh(last.sample));
    assert!(limits.cutoff(&mut w, last, RUN).is_none());
}

#[test]
fn a_frozen_reading_must_not_restart_the_clock_at_launch_or_at_the_first_tick() {
    let gap = NonZeroU64::new(60).unwrap();
    let mut late = prepared(10000);
    let begin = Instant::now() - Duration::from_millis(61);
    assert!(
        late.monitor_reservation_since(sample(), gap, begin)
            .is_none()
    );
    assert!(!late.start(sample()));

    let mut before = prepared(10000);
    let mut held = before.monitor_reservation(sample(), gap).unwrap();
    let (active, mut live) = monitored(60);
    thread::sleep(Duration::from_millis(75));
    assert!(!before.start(sample()));
    assert!(!held.refresh(sample()));
    let (mut unit, _) = mock();
    unit.exit = Some(true);
    assert_eq!(
        watch(unit, active, reading, TIMING).unwrap().wait(),
        Outcome::Interrupted
    );
    assert!(!live.refresh(sample()));

    let mut restored = prepared(10000);
    let _feed = restored
        .monitor_reservation(sample(), NonZeroU64::new(600).unwrap())
        .unwrap();
    assert!(restored.start(sample()));
    let (mut unit, _) = mock();
    unit.exit = Some(true);
    assert_eq!(
        watch(unit, restored, reading, TIMING).unwrap().wait(),
        Outcome::Completed
    );
}

#[test]
fn the_timer_reaps_a_stalled_observer_even_if_the_source_clock_freezes() {
    let (w, mut feed) = monitored(60);
    let mut other = Sleeper::spawn();
    let guard = watch(Sleeper::spawn(), w, reading, TIMING).unwrap();
    let start = Instant::now();
    while !guard.finished() && start.elapsed() < Duration::from_secs(2) {
        let _ = feed.refresh(sample());
        thread::sleep(Duration::from_millis(5));
    }
    assert!(guard.finished());
    assert_eq!(guard.wait(), Outcome::Interrupted);
    assert!(!feed.refresh(sample()));
    assert_eq!(other.try_exit().unwrap(), None);
}

#[test]
fn a_finished_unit_needs_a_live_reservation_during_the_final_observation() {
    for (elapsed, drop_authority, expected) in [
        (100, false, Outcome::Completed),
        (600, false, Outcome::Interrupted),
        (601, false, Outcome::Interrupted),
        (100, true, Outcome::Interrupted),
    ] {
        let (mut unit, _) = mock();
        unit.exit = Some(true);
        let (w, feed) = monitored(600);
        let mut final_read = false;
        let clock = move || {
            let mut r = reading()?;
            if final_read {
                r.sample.monotonic_ms += elapsed;
                r.sample.unix_ms += elapsed as i64;
                if drop_authority {
                    feed.revoke();
                }
            }
            final_read = true;
            Some(r)
        };
        let handle = watch(unit, w, clock, TIMING).unwrap();
        assert_eq!(handle.wait(), expected);
    }
}
