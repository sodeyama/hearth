use super::*;

struct Clocked<'a> {
    backend: Backend<'a>,
    readings: std::cell::RefCell<Vec<Sample>>,
}

impl Enforcer for Clocked<'_> {
    fn host_directory(&self) -> &Path {
        self.backend.host_directory()
    }

    fn exclusive_pool(&self) -> Option<Pool> {
        self.backend.exclusive_pool()
    }

    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        let (r, at) = self.backend.live(ticket)?;
        Some((r, self.readings.borrow_mut().pop().unwrap_or(at)))
    }
}

impl ManagedGuard for Clocked<'_> {
    type Running = Target;
    fn open_view(&self) -> Option<View<'_>> {
        self.backend.open_view()
    }
    fn start_fixed(
        &mut self,
        target: Target,
        window: Window,
        job: &ApprovedJob,
        task: &hearth_client::managed::Task,
    ) -> Result<Target> {
        self.backend.start_fixed(target, window, job, task)
    }
}

#[tokio::test]
async fn scheduled_input_keeps_the_booked_margin_on_both_sides_of_the_controller_check() {
    let mut lab = Pilot::open(1).await;
    let mut config = lab.home.config().clone();
    config.policy.lease_secs = 30;
    let home = Broker::open(config).unwrap().with_device_control().unwrap();
    let node = &mut lab.nodes[0];
    let offered = lab.plan.offers[0].body.reference();
    let r = node.proposal(1, 300_000);
    let mut source = node.local.clone();
    source.observed = Some(r);
    source.at.unix_ms = r.begins_ms;
    source.at.monotonic_ms = 0;
    let mut local = Book::open(&source).unwrap();
    local.install_schedule().unwrap();
    local
        .schedule(r.holder)
        .unwrap()
        .grant(r, source.at, BUDGET)
        .unwrap();
    let (mut book, held, request) = node.take(offered, 1, r, &source);
    let reply = home.poll_managed(&request).unwrap();
    node.confirm(&lab.plan, &request, &reply);
    let assignment = || Assignment {
        home: &home,
        plan: &lab.plan,
        request: &request,
        reply: &reply,
    };
    let mut guard = Clocked {
        backend: Backend {
            node,
            state: &Cell::new(State::Ready),
            starts: 0,
        },
        readings: Default::default(),
    };
    let unit = [91; 32];
    let target = assignment()
        .before_inputs(&mut book, held, &mut guard)
        .unwrap()
        .prepare(&mut book, unit)
        .unwrap()
        .launch(&mut book)
        .unwrap();
    assert_eq!(guard.backend.starts, 1);
    let permit = &reply.award.as_ref().unwrap().permit.body;
    assert!(permit.expires < r.ends_ms);
    assert_eq!(permit.expires - permit.issued, 30_000);
    let cutoff = permit.expires - BUDGET.get() as i64;
    let read = |offset: i64, error_ms| {
        let unix_ms = cutoff + offset;
        Sample {
            unix_ms,
            monotonic_ms: (unix_ms - r.begins_ms).try_into().unwrap(),
            error_ms,
            ..source.at
        }
    };
    let mut mismatches = Vec::new();
    let mut probe = |book: &mut Book, first, last, allowed| {
        guard.readings.replace(vec![last, first]);
        let mut entered = 0;
        let result = assignment().under_hold(book, &guard, target, |run, id| {
            assert_eq!(id, unit);
            assert_eq!(run.request, &request);
            entered += 1;
            Ok(())
        });
        if result.is_ok() != allowed || entered != u32::from(allowed) {
            mismatches.push((first, last, allowed, result, entered));
        }
        if allowed {
            assert!(guard.readings.borrow().is_empty());
        }
        assert_eq!(book.outstanding().unwrap(), Some(r));
        assert_eq!(book.target(&r).unwrap(), target);
    };
    let from = permit.issued - cutoff;
    probe(&mut book, read(from, 0), read(from, 0), true);
    probe(&mut book, read(from + 1, 1), read(from + 2, 0), true);
    probe(&mut book, read(from + 1, 2), read(from + 2, 0), false);
    for error in [0, 4] {
        for offset in [-1, 0, 1] {
            let last = read(offset - i64::from(error), error);
            probe(&mut book, read(-10, 0), last, offset < 0);
            probe(&mut book, last, last, offset < 0);
        }
    }
    probe(&mut book, read(-5, 4), read(-4, 0), true);
    probe(&mut book, read(-4, 4), read(-4, 0), false);
    let resumed = Sample {
        wake_generation: source.at.wake_generation + 1,
        ..read(-1, 0)
    };
    probe(&mut book, read(-5, 0), resumed, false);
    probe(&mut book, resumed, resumed, false);
    probe(&mut book, read(-2, 0), read(-1, 0), true);
    local.schedule(r.holder).unwrap().cancel(r).unwrap();
    probe(&mut book, read(-2, 0), read(-1, 0), false);
    assert!(mismatches.is_empty(), "{mismatches:?}");
}
