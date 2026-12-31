use super::*;

const OLD_STOP: u64 = 37_500;

fn monitored_near_cutoff() -> (Window, ReservationFeed) {
    let mut w = Window::new(LIMITS, INITIAL, clock(0)).unwrap();
    let first = clock(OLD_STOP - 4000);
    let mut source = w
        .monitor_reservation(first, NonZeroU64::new(5000).unwrap())
        .unwrap();
    assert!(w.start(first));
    let before = clock(OLD_STOP - 2);
    assert!(source.refresh(before));
    assert_eq!(w.observe(before, Observation::Valid), Action::Continue);
    assert_eq!(w.next_check_ms(), OLD_STOP);
    (w, source)
}

#[test]
fn neither_clock_may_cross_a_wake_or_rollback_while_a_renewal_is_in_flight() {
    for t in [OLD_STOP - 1, OLD_STOP, OLD_STOP + 1] {
        for from_reader in [false, true] {
            for (wake, backwards) in [(false, false), (true, false), (false, true), (true, true)] {
                let (mut w, mut source) = monitored_near_cutoff();
                let mut changed = clock(t);
                if wake {
                    changed.wake_generation += 1;
                }
                if backwards {
                    changed.unix_ms = clock(OLD_STOP - 2).unix_ms - 1;
                }
                let worker = if from_reader {
                    assert_eq!(source.refresh(changed), !wake && !backwards);
                    clock(t)
                } else {
                    assert!(source.refresh(clock(t)));
                    changed
                };
                let renewal = w.renew(worker, NEXT);
                if t < OLD_STOP && !wake && !backwards {
                    assert_eq!(renewal, Renewal::Applied);
                    assert!(w.carries(NEXT));
                    assert_eq!(
                        w.observe(clock(OLD_STOP + 1), Observation::Valid),
                        Action::Continue
                    );
                } else {
                    assert_eq!(renewal, Renewal::Stopped(Action::Interrupt));
                    assert!(!w.carries(INITIAL));
                    assert!(!w.carries(NEXT));
                    assert!(!source.refresh(clock(OLD_STOP + 2)));
                    assert_eq!(
                        w.renew(clock(OLD_STOP + 3), NEXT),
                        Renewal::Stopped(Action::Interrupt)
                    );
                    assert!(!w.stopped_on_reservation_loss());
                }
            }
        }
    }
}

#[test]
fn a_frozen_window_can_only_lose_time_on_a_late_reply_or_a_shorter_booking() {
    for frozen in [Observation::Finish, Observation::BrokerOffline] {
        for stop in [OLD_STOP, OLD_STOP - 1] {
            for t in [stop - 1, stop, stop + 1] {
                let (mut w, mut source) = monitored_near_cutoff();
                let now = clock(OLD_STOP - 2);
                assert_eq!(w.observe(now, frozen), Action::Continue);
                let end = clock(stop).unix_ms
                    + i64::from(now.error_ms)
                    + i64::try_from(LIMITS.shutdown_ms.get()).unwrap();
                assert_eq!(w.shorten_reservation(now, end), Action::Continue);
                assert_eq!(w.next_check_ms(), stop);
                assert!(source.refresh(clock(t)));
                let answer = w.renew(clock(t), NEXT);
                if t < stop {
                    assert_eq!(answer, Renewal::Ignored);
                    assert_eq!(w.cutoff_ms(), stop);
                    assert_eq!(
                        w.observe(clock(stop), Observation::Valid),
                        Action::Interrupt
                    );
                } else {
                    assert_eq!(answer, Renewal::Stopped(Action::Interrupt));
                }
                assert!(!w.carries(NEXT));
                assert!(!source.refresh(clock(stop + 2)));
                assert!(!w.stopped_on_reservation_loss());
            }
        }
    }
}
