use super::*;

mod renewal;

fn clock(elapsed: u64) -> Sample {
    Sample {
        unix_ms: 100_000 + i64::try_from(elapsed).unwrap(),
        monotonic_ms: elapsed,
        error_ms: 500,
        wake_generation: 1,
    }
}

const INITIAL: Permit = Permit {
    sequence: 1,
    issued_ms: 99_000,
    expires_ms: 145_000,
};
const NEXT: Permit = Permit {
    sequence: 2,
    issued_ms: 120_000,
    expires_ms: 160_000,
};
const LIMITS: Limits = Limits {
    valid_from_ms: 80_000,
    lease_end_ms: 200_000,
    consent_end_ms: 185_000,
    policy_end_ms: 180_000,
    reservation_end_ms: Some(175_000),
    shutdown_ms: NonZeroU64::new(7_000).unwrap(),
};

#[test]
fn only_an_in_time_loss_can_explain_the_first_interruption() {
    for (reason, at, expected) in [
        (Observation::ReservationLost, clock(1), true),
        (Observation::ReservationLost, clock(37_499), true),
        (Observation::ReservationLost, clock(37_500), false),
        (Observation::ReservationLost, clock(50_000), false),
        (
            Observation::ReservationLost,
            Sample {
                wake_generation: 2,
                ..clock(1)
            },
            false,
        ),
        (Observation::ReservationUnknown, clock(1), false),
        (Observation::Veto, clock(1), false),
    ] {
        let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
        assert!(w.start(clock(0)));
        assert_eq!(w.observe(at, reason), Action::Interrupt);
        assert_eq!(w.stopped_on_reservation_loss(), expected);
        assert_eq!(
            w.observe(clock(2), Observation::ReservationLost),
            Action::Interrupt
        );
        assert_eq!(w.stopped_on_reservation_loss(), expected);
    }
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    assert_eq!(
        w.observe(clock(1), Observation::ReservationLost),
        Action::Decline
    );
    assert!(!w.stopped_on_reservation_loss());
}

#[test]
fn missed_checks_and_a_prior_finish_cannot_be_counted_as_reservation_stops() {
    for (lost, at, flag, expected) in [
        (false, 1, Observation::Valid, true),
        (true, 1, Observation::Valid, false),
        (false, 3000, Observation::Valid, false),
        (false, 1, Observation::Finish, false),
        (false, 1, Observation::BrokerOffline, false),
    ] {
        let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
        let feed = w
            .monitor_reservation(clock(0), NonZeroU64::new(3000).unwrap())
            .unwrap();
        assert!(w.start(clock(0)));
        assert_eq!(w.observe(clock(0), flag), Action::Continue);
        if lost {
            feed.revoke();
        }
        assert_eq!(
            w.observe(clock(at), Observation::ReservationLost),
            Action::Interrupt
        );
        assert_eq!(w.stopped_on_reservation_loss(), expected);
    }
}

#[test]
fn a_replaced_or_vetoed_permit_cannot_authorize_a_prepared_unit() {
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    assert!(w.carries(INITIAL));
    for other in [
        Permit {
            sequence: 2,
            ..INITIAL
        },
        Permit {
            issued_ms: INITIAL.issued_ms + 1,
            ..INITIAL
        },
        Permit {
            expires_ms: INITIAL.expires_ms - 1,
            ..INITIAL
        },
    ] {
        assert!(!w.carries(other));
    }
    assert_eq!(
        w.observe(clock(2), Observation::ReservationLost),
        Action::Decline
    );
    assert!(!w.carries(INITIAL));
}

#[test]
fn preparation_stays_with_the_same_window_even_if_a_monitor_is_added_later() {
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    let before = w.binding();
    let mut other = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    assert!(!before.matches(&other));
    let theirs = other.binding();
    assert!(theirs.matches(&other));
    assert!(!before.matches(&other));
    assert!(!theirs.matches(&w));
    let feed = w
        .monitor_reservation(clock(1), NonZeroU64::new(3000).unwrap())
        .unwrap();
    let mut moved = w;
    let after = moved.binding();
    assert!(before.matches(&moved) && after.matches(&moved));
    drop(feed);
    assert!(before.matches(&moved));
    assert!(!moved.start(clock(2)));
    assert!(other.start(clock(2)));
    assert!(!before.matches(&other));
}

#[test]
fn a_new_permit_can_outlive_the_first_without_extending_the_host_reservation() {
    let gap = NonZeroU64::new(7000).unwrap();
    let limits = Limits {
        reservation_end_ms: Some(151000),
        ..LIMITS
    };
    let mut w = Window::new(limits, INITIAL, clock(0)).unwrap();
    let mut feed = w.monitor_reservation(clock(1), gap).unwrap();
    assert_eq!(w.max_silence_ms(), Some(gap));
    assert_eq!(w.next_check_ms(), 7001);
    assert!(w.start(clock(2)));
    for t in (5000..=40000).step_by(5000) {
        assert!(feed.refresh(clock(t)));
        assert_eq!(w.observe(clock(t), Observation::Valid), Action::Continue);
        if t == 25000 {
            assert_eq!(w.renew(clock(t), NEXT), Renewal::Applied);
        }
    }
    assert_eq!(w.observation_ms(), Some(43500));
    assert_eq!(w.next_check_ms(), 43500);
    assert_eq!(
        w.observe(clock(43499), Observation::Valid),
        Action::Continue
    );
    assert!(!feed.refresh(clock(43500)));
    assert_eq!(
        w.observe(clock(43500), Observation::Valid),
        Action::Interrupt
    );
}

fn monitored() -> (Window, ReservationFeed) {
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    let feed = w
        .monitor_reservation(clock(1), NonZeroU64::new(100).unwrap())
        .unwrap();
    assert!(w.start(clock(2)));
    (w, feed)
}

#[test]
fn an_observation_must_arrive_and_be_applied_before_the_old_deadline() {
    let (mut w, mut feed) = monitored();
    assert!(feed.refresh(clock(100)));
    assert_eq!(w.observe(clock(101), Observation::Valid), Action::Interrupt);
    assert!(!feed.refresh(clock(102)));
    let (mut w, mut feed) = monitored();
    assert!(feed.refresh(clock(100)));
    assert_eq!(w.observe(clock(100), Observation::Valid), Action::Continue);
    assert!(feed.refresh(clock(100)));
    assert_eq!(w.observe(clock(199), Observation::Valid), Action::Continue);
    assert_eq!(w.observe(clock(200), Observation::Valid), Action::Interrupt);
    for loss in [101, 102] {
        let (mut w, mut feed) = monitored();
        assert!(!feed.refresh(clock(loss)));
        assert_eq!(
            w.observe(clock(loss), Observation::Valid),
            Action::Interrupt
        );
    }
}

#[test]
fn a_dropped_source_or_an_inconsistent_sample_can_only_stop_its_own_attempt() {
    let (mut w, mut feed) = monitored();
    let (mut other, sentinel) = monitored();
    assert!(feed.refresh(clock(3)));
    drop(feed);
    assert_eq!(w.observe(clock(4), Observation::Valid), Action::Interrupt);
    for invalid in [
        clock(0),
        Sample {
            wake_generation: 2,
            ..clock(3)
        },
        Sample {
            unix_ms: 104000,
            ..clock(4)
        },
    ] {
        let (mut w, mut feed) = monitored();
        assert!(!feed.refresh(invalid));
        assert_eq!(w.observe(clock(5), Observation::Valid), Action::Interrupt);
        assert!(!feed.refresh(clock(6)));
    }
    assert_eq!(
        other.observe(clock(7), Observation::Valid),
        Action::Continue
    );
    sentinel.revoke();
    assert_eq!(
        other.observe(clock(8), Observation::Finish),
        Action::Interrupt
    );
}

#[test]
fn a_monitor_cannot_be_replaced_or_buy_a_later_permit() {
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    let gap = NonZeroU64::new(7000).unwrap();
    let mut feed = w.monitor_reservation(clock(1), gap).unwrap();
    assert!(w.start(clock(2)));
    for t in (5000..=35000).step_by(5000) {
        assert!(feed.refresh(clock(t)));
        assert_eq!(w.observe(clock(t), Observation::Valid), Action::Continue);
    }
    assert_eq!(w.cutoff_ms(), 37500);
    assert!(feed.refresh(clock(37500)));
    assert_eq!(w.next_check_ms(), 37500);
    assert_eq!(
        w.observe(clock(37500), Observation::Valid),
        Action::Interrupt
    );
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    let mut old = w.monitor_reservation(clock(1), gap).unwrap();
    assert!(w.monitor_reservation(clock(2), gap).is_none());
    assert!(!old.refresh(clock(3)));
    assert!(!w.start(clock(4)));
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    assert!(
        w.monitor_reservation(clock(1), NonZeroU64::new(7001).unwrap())
            .is_none()
    );
    assert!(!w.start(clock(2)));
    let (mut w, mut source) = monitored();
    assert_eq!(w.observe(clock(8), Observation::Veto), Action::Interrupt);
    assert!(!source.refresh(clock(9)));
}
fn running() -> Window {
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    assert!(w.start(clock(1)));
    w
}

#[test]
fn a_fresh_grant_does_not_forget_an_older_reservation_sample() {
    let reservation = Sample {
        error_ms: 1000,
        ..clock(0)
    };
    let grant = Sample {
        error_ms: 10,
        ..clock(1000)
    };
    let permit = Permit {
        issued_ms: 100_900,
        ..INITIAL
    };
    let window = Window::after(LIMITS, permit, reservation, grant).unwrap();
    assert_eq!(window.cutoff_ms(), 37_000);
    for invalid in [
        Sample {
            wake_generation: 2,
            ..grant
        },
        Sample {
            unix_ms: 110_000,
            ..grant
        },
        Sample {
            unix_ms: 99_000,
            ..grant
        },
    ] {
        assert!(Window::after(LIMITS, permit, reservation, invalid).is_none());
    }
    assert!(Window::after(LIMITS, INITIAL, clock(2), clock(1)).is_none());
}

#[test]
fn renewal_preserves_intermediate_samples_and_fixed_hard_limits() {
    let limits = Limits {
        reservation_end_ms: Some(135_000),
        ..LIMITS
    };
    for offset in [-500, 500] {
        let mut w = Window::new(limits, INITIAL, clock(0)).unwrap();
        assert!(w.start(clock(1)));
        let precise = Sample {
            unix_ms: 101_500,
            error_ms: 0,
            ..clock(1000)
        };
        assert_eq!(w.observe(precise, Observation::Valid), Action::Continue);
        assert_eq!(w.observe(clock(2000), Observation::Valid), Action::Continue);
        let later = Sample {
            unix_ms: 122_000 + offset,
            error_ms: 0,
            ..clock(22_000)
        };
        assert_eq!(
            w.renew(later, NEXT),
            if offset == 500 {
                Renewal::Applied
            } else {
                Renewal::Stopped(Action::Interrupt)
            }
        );
        assert_eq!(w.cutoff_ms(), 27_500);
        assert_eq!(
            w.observe(later, Observation::Valid),
            if offset == 500 {
                Action::Continue
            } else {
                Action::Interrupt
            }
        );
    }
}

#[test]
fn earliest_expiry_includes_error_and_shutdown_time() {
    let mut local = LIMITS;
    local.reservation_end_ms = None;
    let mut booked = LIMITS;
    booked.reservation_end_ms = Some(115_000);
    let mut consent = LIMITS;
    consent.consent_end_ms = 125_000;
    let mut policy = LIMITS;
    policy.policy_end_ms = 135_000;
    for (limits, expected) in [
        (LIMITS, 37_500),
        (local, 37_500),
        (booked, 7_500),
        (consent, 17_500),
        (policy, 27_500),
    ] {
        for delta in [-1, 0, 1] {
            let mut w = Window::new(limits, INITIAL, clock(0)).unwrap();
            assert_eq!(w.cutoff_ms(), expected);
            let at = clock(expected.checked_add_signed(delta).unwrap());
            assert_eq!(w.start(at), delta < 0);
            assert!(!w.start(at));
            if delta < 0 {
                assert_eq!(
                    w.observe(clock(expected), Observation::Valid),
                    Action::Interrupt
                );
            }
        }
    }
}

#[test]
fn windows_are_finite_and_use_both_sides_of_clock_error() {
    let issue = |issued_ms| {
        Window::new(
            LIMITS,
            Permit {
                issued_ms,
                ..INITIAL
            },
            clock(0),
        )
    };
    assert!(issue(99_500).is_some());
    assert!(issue(99_501).is_none());
    assert!(issue(85_000).is_some());
    assert!(issue(84_999).is_none());
    for sample in [
        clock(37_500),
        Sample {
            monotonic_ms: u64::MAX,
            ..clock(0)
        },
        Sample {
            unix_ms: i64::MAX,
            ..clock(0)
        },
        Sample {
            unix_ms: i64::MIN,
            ..clock(0)
        },
    ] {
        assert!(Window::new(LIMITS, INITIAL, sample).is_none());
    }
    assert!(Window::new(LIMITS, NEXT, clock(29_000)).is_none());
    let mut short = LIMITS;
    short.lease_end_ms = 144_999;
    assert!(Window::new(short, INITIAL, clock(0)).is_none());
}

#[test]
fn a_veto_wins_before_and_after_start_and_cannot_be_undone() {
    for signal in [
        Observation::Veto,
        Observation::GuardLost,
        Observation::ReservationLost,
        Observation::ReservationUnknown,
        Observation::BrokerOffline,
        Observation::Finish,
    ] {
        let mut waiting = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
        assert_eq!(waiting.observe(clock(1), signal), Action::Decline);
        assert!(!waiting.start(clock(2)));
        let mut active = running();
        if matches!(signal, Observation::BrokerOffline | Observation::Finish) {
            assert_eq!(active.observe(clock(2), signal), Action::Continue);
            assert_eq!(active.renew(clock(22_000), NEXT), Renewal::Ignored);
            assert_eq!(
                active.observe(clock(37_499), Observation::Valid),
                Action::Continue
            );
            assert_eq!(
                active.observe(clock(37_500), Observation::Valid),
                Action::Interrupt
            );
        } else {
            assert_eq!(active.observe(clock(2), signal), Action::Interrupt);
            assert_eq!(
                active.renew(clock(22_000), NEXT),
                Renewal::Stopped(Action::Interrupt)
            );
        }
        assert_eq!(
            active.observe(clock(40_000), Observation::Valid),
            Action::Interrupt
        );
    }
}

#[test]
fn clock_rollback_sleep_and_drift_latch_the_veto() {
    for sample in [
        clock(0),
        Sample {
            wake_generation: 2,
            ..clock(2)
        },
        Sample {
            unix_ms: 90_000,
            ..clock(2)
        },
        Sample {
            unix_ms: 110_000,
            ..clock(2)
        },
    ] {
        let mut w = running();
        assert_eq!(w.observe(sample, Observation::Valid), Action::Interrupt);
        assert_eq!(
            w.renew(clock(32_000), NEXT),
            Renewal::Stopped(Action::Interrupt)
        );
    }
}

#[test]
fn no_time_from_replaying_or_processing_a_renewal_too_late() {
    let mut w = running();
    for permit in [
        INITIAL,
        Permit {
            sequence: 3,
            ..NEXT
        },
        Permit {
            issued_ms: 99_000,
            ..NEXT
        },
    ] {
        assert_eq!(w.renew(clock(30_000), permit), Renewal::Ignored);
        assert_eq!(w.cutoff_ms(), 37_500);
    }
    assert_eq!(w.renew(clock(37_499), NEXT), Renewal::Applied);
    assert_eq!(w.cutoff_ms(), 52_500);
    assert_eq!(w.renew(clock(40_000), NEXT), Renewal::Ignored);
    assert_eq!(w.cutoff_ms(), 52_500);
    for t in [37_500, 37_501] {
        let mut late = running();
        assert_eq!(
            late.renew(clock(t), NEXT),
            Renewal::Stopped(Action::Interrupt)
        );
        assert_eq!(
            late.observe(clock(t), Observation::Valid),
            Action::Interrupt
        );
    }
}

#[test]
fn drift_cannot_accumulate_and_a_shorter_reservation_wins() {
    let expired = Permit {
        expires_ms: 129_500,
        ..NEXT
    };
    assert_eq!(
        running().renew(clock(22_000), expired),
        Renewal::Stopped(Action::Interrupt)
    );
    let mut w = running();
    let sample = |elapsed| Sample {
        unix_ms: 100_000 + 2 * elapsed as i64,
        ..clock(elapsed)
    };
    assert_eq!(w.observe(sample(800), Observation::Valid), Action::Continue);
    assert_eq!(
        w.observe(sample(1_200), Observation::Valid),
        Action::Interrupt
    );
    let mut w = running();
    assert_eq!(w.shorten_reservation(clock(2), 120_000), Action::Continue);
    assert_eq!(w.cutoff_ms(), 12_500);
    assert_eq!(w.shorten_reservation(clock(3), 150_000), Action::Continue);
    assert_eq!(w.cutoff_ms(), 12_500);
    assert_eq!(w.shorten_reservation(clock(4), 107_504), Action::Interrupt);
    assert_eq!(w.observe(clock(5), Observation::Valid), Action::Interrupt);
}
