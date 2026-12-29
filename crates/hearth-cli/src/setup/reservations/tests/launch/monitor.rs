use super::*;

struct Probe {
    local: Local,
    attempt: Option<Fingerprint>,
    unit: Option<Fingerprint>,
}

impl Enforcer for Probe {
    fn host_directory(&self) -> &Path {
        self.local.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.local.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        self.local.live(ticket)
    }
}

impl BoundSource for Probe {
    fn assigned(&self) -> Option<(Target, Sample)> {
        Some((
            Target {
                reservation: self.local.observed?,
                attempt: self.attempt,
                unit: self.unit,
            },
            self.local.at,
        ))
    }
}

fn start() -> (TempDir, Local, Book, Prepared, Probe) {
    let (dir, local) = setup();
    let (mut book, hold) = reserve(&local);
    let claim = book.bind(hold, REQUEST, LIMITS, GRANT, &local).unwrap();
    let prepared = book.prepare(claim, RUNTIME).unwrap();
    let probe = Probe {
        local: local.clone(),
        attempt: Some(REQUEST),
        unit: Some(RUNTIME),
    };
    (dir, local, book, prepared, probe)
}

#[test]
fn no_reservation_only_reply_can_monitor_a_bound_unit() {
    for refresh in [false, true] {
        for change in 0..9 {
            let (dir, mut local, mut book, mut prepared, mut probe) = start();
            let watch = refresh.then(|| prepared.monitor(&book, &probe, BUDGET).unwrap());
            match change {
                0 => probe.attempt = None,
                1 => probe.unit = None,
                2 => probe.attempt = Some([101; 32]),
                3 => probe.unit = Some([102; 32]),
                4 => probe.local.observed = None,
                5 => probe.local.observed.as_mut().unwrap().epoch += 1,
                6 => probe.local.authority = None,
                7 => probe.local.root = dir.path().to_owned(),
                _ => probe.local.at.wake_generation += 1,
            }
            if let Some(mut watch) = watch {
                assert!(watch.refresh(&probe).is_err());
                probe.local = local.clone();
                probe.attempt = Some(REQUEST);
                probe.unit = Some(RUNTIME);
                assert!(watch.refresh(&probe).is_err());
            } else {
                assert!(prepared.monitor(&book, &probe, BUDGET).is_err());
            }
            assert!(book.launch(prepared, &mut local).is_err());
            assert_eq!(local.observed, Some(TICKET));
            assert_eq!(book.outstanding().unwrap(), Some(TICKET));
        }
    }
}

#[test]
fn losing_the_observer_before_launch_leaves_the_reservation_held() {
    for live in [false, true] {
        let (_dir, mut local, mut book, mut prepared, probe) = start();
        let mut feed = prepared.monitor(&book, &probe, BUDGET).unwrap();
        feed.refresh(&probe).unwrap();
        let keep = live.then_some(feed);
        assert_eq!(book.launch(prepared, &mut local).is_ok(), live);
        drop(keep);
        assert_eq!(book.outstanding().unwrap(), Some(TICKET));
    }
}
