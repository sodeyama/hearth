use super::*;

fn seeded(w: &Window) -> Boundaries {
    Boundaries::default()
        .before_launch(w, sample(), Instant::now())
        .unwrap()
}

fn attaching(
    clock: impl FnMut() -> Option<Reading> + Send + 'static,
) -> (Watch, mpsc::Receiver<()>) {
    let (unit, killed) = mock();
    let w = active(4000);
    let mut limits = seeded(&w);
    limits.attaching = true;
    (
        watch_driver(unit, w, limits, clock, TIMING).unwrap(),
        killed,
    )
}

#[test]
fn no_input_before_both_live_authorization_and_a_new_sample() {
    let (reads, replies) = mpsc::channel();
    let (next, source) = mpsc::channel();
    let (watch, killed) = attaching(move || {
        reads.send(()).ok()?;
        source.recv_timeout(Duration::from_secs(2)).ok()?;
        reading()
    });
    replies.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!watch.input_ready());
    assert!(watch.authorize_input());
    assert!(!watch.authorize_input());
    next.send(()).unwrap();
    replies.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!watch.input_ready());
    next.send(()).unwrap();
    replies.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(watch.input_ready());
    assert!(watch.control().finish());
    assert!(watch.input_ready());
    assert!(watch.control().interrupt());
    assert!(!watch.input_ready());
    assert_eq!(watch.wait(), Outcome::Interrupted);
    killed.try_recv().unwrap();
}

#[test]
fn an_early_finish_or_disconnect_never_opens_the_input_gate() {
    for authorized in [false, true] {
        let (watch, killed) = attaching(reading);
        assert!(watch.control().finish());
        assert!(!watch.authorize_input());
        assert!(!watch.input_ready());
        assert_eq!(watch.wait(), Outcome::Interrupted);
        killed.try_recv().unwrap();
        let (next, source) = mpsc::channel();
        let (watch, killed) = attaching(move || {
            source.recv_timeout(Duration::from_secs(2)).ok()?;
            let mut r = reading()?;
            r.observation = Observation::BrokerOffline;
            Some(r)
        });
        if authorized {
            assert!(watch.authorize_input());
        }
        next.send(()).unwrap();
        assert_eq!(watch.wait(), Outcome::Interrupted);
        killed.try_recv().unwrap();
    }
}

#[test]
fn a_frozen_sample_cannot_replace_the_preparation_deadline() {
    let mut w = prepared_expiries(5000, 45);
    let _feed = w
        .monitor_reservation(sample(), NonZeroU64::new(400).unwrap())
        .unwrap();
    let now = Instant::now();
    let then = now - Duration::from_millis(60);
    let mut prior = Boundaries::default();
    assert_eq!(
        prior.anchor(&w, sample(), then),
        Some(then + Duration::from_millis(45))
    );
    assert!(prior.reservation.unwrap().1 > now + Duration::from_millis(300));
    assert!(prior.before_launch(&w, sample(), now).is_none());
    let mut fresh = Boundaries::default();
    assert_eq!(
        fresh.anchor(&w, sample(), now),
        Some(now + Duration::from_millis(45))
    );
}

#[test]
fn shortening_an_earlier_permit_uses_its_original_time_origin() {
    let mut w = prepared(5000);
    let mut limits = Boundaries::default();
    let started = Instant::now();
    let later = started + Duration::from_millis(500);
    assert_eq!(
        limits.anchor(&w, sample(), started),
        Some(started + Duration::from_secs(5))
    );
    assert_eq!(w.shorten_reservation(sample(), 104_000), Action::MayStart);
    assert_eq!(
        limits.anchor(&w, sample(), later),
        Some(started + Duration::from_secs(3))
    );
}

#[test]
fn every_driver_read_including_the_last_must_fit_before_shutdown() {
    let mut w = active(5000);
    for (silence, last) in [(0, 744), (300, 444)] {
        let _feed = NonZeroU64::new(silence).map(|wait| {
            w = prepared(5000);
            let feed = w.monitor_reservation(sample(), wait).unwrap();
            assert!(w.start(sample()));
            feed
        });
        for confirm in last..=last + 1 {
            let timing = Timing {
                confirm_within: Duration::from_millis(confirm),
                ..TIMING
            };
            assert!(timing.fits(&w));
            assert_eq!(timing.fits_driver(&w), confirm == last);
        }
    }
}

#[test]
fn a_dropped_reader_and_a_fresh_success_have_different_outcomes() {
    for available in [false, true] {
        let (mut unit, _) = mock();
        unit.exit = Some(true);
        let w = active(5000);
        let limits = seeded(&w);
        let clock = move || {
            thread::sleep(Duration::from_millis(10));
            available.then(reading).flatten()
        };
        let handle = watch_driver(unit, w, limits, clock, TIMING).unwrap();
        assert_eq!(
            handle.wait(),
            if available {
                Outcome::Completed
            } else {
                Outcome::Interrupted
            }
        );
    }
}

#[test]
fn no_late_read_can_rescue_a_stalled_start_or_an_unchecked_exit() {
    for (exited, confirm, expected) in [
        (false, true, Outcome::Interrupted),
        (true, true, Outcome::Interrupted),
        (false, false, Outcome::Unconfirmed),
    ] {
        let (mut unit, killed) = mock();
        unit.exit = exited.then_some(true);
        unit.confirm = confirm;
        let w = active(8000);
        let limits = seeded(&w);
        let (release, block) = mpsc::channel();
        let (resumed, seen) = mpsc::channel();
        let mut skip = exited;
        let clock = move || {
            if !std::mem::take(&mut skip) {
                block.recv_timeout(Duration::from_secs(4)).ok()?;
                resumed.send(()).ok()?;
            }
            reading()
        };
        let watch = watch_driver(unit, w, limits, clock, TIMING).unwrap();
        assert_eq!(watch.wait(), expected);
        assert_eq!(killed.try_recv().is_ok(), !exited);
        release.send(()).unwrap();
        seen.recv_timeout(Duration::from_secs(2)).unwrap();
    }
}

#[test]
fn the_original_launch_limit_is_not_replaced_by_a_new_timer() {
    let w = active(5000);
    let mut limits = seeded(&w);
    limits.permit = Some((w.cutoff_ms(), Instant::now()));
    let (unit, killed) = mock();
    let (called, calls) = mpsc::channel();
    let handle = watch_driver(
        unit,
        w,
        limits,
        move || {
            called.send(()).unwrap();
            reading()
        },
        TIMING,
    )
    .unwrap();
    assert_eq!(handle.wait(), Outcome::Interrupted);
    assert!(killed.try_recv().is_ok());
    assert!(calls.try_recv().is_err());
}

#[test]
fn an_emergency_still_interrupts_during_a_read() {
    let (unit, stopped) = mock();
    let (ready, started) = mpsc::channel();
    let (send, blocked) = mpsc::channel();
    let w = active(8000);
    let limits = seeded(&w);
    let handle = watch_driver(
        unit,
        w,
        limits,
        move || {
            ready.send(()).ok()?;
            blocked.recv_timeout(Duration::from_secs(4)).ok()?;
            reading()
        },
        TIMING,
    )
    .unwrap();
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(handle.control().interrupt());
    stopped.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(handle.wait(), Outcome::Interrupted);
    send.send(()).unwrap();
}
