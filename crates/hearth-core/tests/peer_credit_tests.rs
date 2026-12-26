//! A peer cannot make room for more work by saying it paid (RFC-0008 §6.2).

use hearth_core::PeerCredit;

#[test]
fn only_work_in_the_other_direction_or_a_write_off_makes_room_again() {
    let mut credit = PeerCredit::default();
    assert_eq!(credit.max_quote(5.0).unwrap(), 5.0);
    credit.held_ncu = 3.0;
    assert_eq!(credit.max_quote(5.0).unwrap(), 2.0);
    assert!(credit.write_off(1.0).is_err());
    credit.held_ncu = 0.0;
    credit.delivered_ncu = 3.0;
    assert_eq!(credit.max_quote(5.0).unwrap(), 2.0);
    credit.held_ncu = 2.0;
    assert_eq!(credit.max_quote(5.0).unwrap(), 0.0);
    // A lower limit does not cancel old promises.
    assert_eq!(credit.max_quote(1.0).unwrap(), 0.0);
    credit.owed_ncu = 1.0;
    assert_eq!(credit.max_quote(5.0).unwrap(), 1.0);
    assert!(credit.write_off(2.5).is_err());
    credit.write_off(0.5).unwrap();
    assert_eq!(credit.max_quote(5.0).unwrap(), 1.5);
    assert!(credit.write_off(2.0).is_err());
    credit.write_off(1.5).unwrap();
    assert_eq!(credit.max_quote(5.0).unwrap(), 3.0);
    assert!(credit.write_off(0.01).is_err());
    // Even at a limit of zero a Guild can pay off its own debt.
    credit.owed_ncu = 7.0;
    assert_eq!(credit.max_quote(0.0).unwrap(), 4.0);
}

#[test]
fn bad_amounts_do_not_lift_limits() {
    let good = PeerCredit {
        delivered_ncu: 4.0,
        ..PeerCredit::default()
    };
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.5] {
        assert!(good.max_quote(bad).is_err());
        let mut credit = good;
        assert!(credit.write_off(bad).is_err());
        assert_eq!(credit, good);
        for broken in [
            PeerCredit {
                held_ncu: bad,
                ..good
            },
            PeerCredit {
                delivered_ncu: bad,
                ..good
            },
            PeerCredit {
                owed_ncu: bad,
                ..good
            },
            PeerCredit {
                written_off_ncu: bad,
                ..good
            },
        ] {
            assert!(broken.max_quote(1.0).is_err());
        }
    }
    let mut credit = good;
    assert!(credit.write_off(0.0).is_err());
    assert!(credit.write_off(4.01).is_err());
    assert_eq!(credit, good);
    credit.owed_ncu = f64::MAX;
    assert!(credit.max_quote(f64::MAX).is_err());
    credit.owed_ncu = 0.0;
    credit.delivered_ncu = f64::MAX;
    credit.written_off_ncu = 10.0;
    assert!(credit.write_off(f64::MIN_POSITIVE).is_err());
}
