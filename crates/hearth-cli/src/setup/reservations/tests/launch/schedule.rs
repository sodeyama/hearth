use super::*;

#[test]
fn cancellation_is_visible_to_another_profile_at_every_launch_boundary() {
    for step in 0..=4 {
        let (_dir, mut local) = setup();
        let mut b = Book::open(&local).unwrap();
        b.install_schedule().unwrap();
        let mut other = Book::open(&local).unwrap();
        let mut foreign = OWNER;
        foreign.instance = [1; 16];
        let mut rival = Book::open(&local).unwrap();
        let mut impostor = rival.schedule(foreign).unwrap();
        let mut s = other.schedule(OWNER).unwrap();
        let at = local.at;
        s.grant(TICKET, at, BUDGET).unwrap();
        assert!(impostor.outstanding().unwrap().is_none());
        assert!(impostor.live(at).is_err());
        assert!(impostor.cancel(TICKET).is_err());
        assert!(!s.outstanding().unwrap().unwrap().claimed);
        assert_eq!(s.live(at).unwrap().unit, None);
        let mut cancel = |s: &mut Schedule<'_>| {
            s.cancel(TICKET).unwrap();
            assert!(s.live(at).is_err());
            assert!(s.outstanding().unwrap().is_some_and(|b| b.cancelled));
            assert!(
                impostor
                    .grant(
                        Reservation {
                            epoch: 4,
                            ticket: [4; 16],
                            holder: foreign,
                            ..TICKET
                        },
                        at,
                        BUDGET
                    )
                    .is_err()
            );
        };
        let hold = b.reserve(OWNER, TICKET, BUDGET, &local).unwrap();
        assert!(s.outstanding().unwrap().unwrap().claimed);
        if step == 0 {
            cancel(&mut s);
        }
        let claim = b.bind(hold, REQUEST, LIMITS, GRANT, &local);
        if step == 0 {
            assert!(claim.is_err());
            continue;
        }
        let claim = claim.unwrap();
        assert_eq!(s.live(at).unwrap().attempt, Some(REQUEST));
        if step == 1 {
            cancel(&mut s);
        }
        let unit = b.prepare(claim, RUNTIME);
        if step == 1 {
            assert!(unit.is_err());
            continue;
        }
        let unit = unit.unwrap();
        assert_eq!(s.live(at).unwrap(), b.target(&TICKET).unwrap());
        if step == 2 {
            cancel(&mut s);
        }
        let run = b.launch(unit, &mut local);
        if step == 2 {
            assert!(run.is_err() && local.observed.is_some());
            continue;
        }
        assert_eq!(run.unwrap(), s.live(at).unwrap());
        assert!(local.observed.is_none());
        if step == 3 {
            cancel(&mut s);
        } else {
            let late = Sample {
                unix_ms: at.unix_ms + 1,
                ..at
            };
            assert!(s.live(late).is_err());
            assert_eq!(s.outstanding().unwrap().unwrap().target.reservation, TICKET);
        }
    }
}
