use super::*;

struct Race<'a> {
    backend: Backend<'a>,
    home: &'a Broker,
    offer: &'a str,
    pending: Cell<Option<u32>>,
}

impl Enforcer for Race<'_> {
    fn host_directory(&self) -> &Path {
        self.backend.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.backend.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        if let Some(n) = self.pending.get() {
            self.pending.set(n.checked_sub(1));
            if n == 0 {
                assert!(
                    self.home
                        .withdraw_permission(&self.backend.node.consent.host, self.offer)
                        .unwrap()
                );
            }
        }
        self.backend.live(ticket)
    }
}

impl ManagedGuard for Race<'_> {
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
        let mut other = Connection::open(self.home.config().data_dir.join("guild.db")).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        let Err(err) = other.transaction_with_behavior(TransactionBehavior::Immediate) else {
            panic!("unguarded start")
        };
        assert_eq!(
            err.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
        self.backend.start_fixed(target, window, job, task)
    }
}

#[tokio::test]
async fn a_withdrawal_during_the_final_reservation_observation_wins_before_start() {
    for trigger in [None, Some(1)] {
        let mut lab = Pilot::open(1).await;
        let home = &lab.home;
        let node = &mut lab.nodes[0];
        let (mut book, held, r, d) = node.poll(home, &lab.plan, 1);
        let assignment = Assignment {
            home,
            plan: &lab.plan,
            request: &r,
            reply: &d,
        };
        let mut guard = Race {
            backend: Backend {
                node,
                state: &Cell::new(State::Ready),
                starts: 0,
            },
            home,
            offer: &r.poll.body.offer,
            pending: Cell::new(None),
        };
        let mut fetch = assignment
            .before_inputs(&mut book, held, &mut guard)
            .unwrap();
        fetch.trial_inputs().1.pending.set(trigger);
        let unit = fetch.prepare(&mut book, [72; 32]).unwrap();
        let launched = unit.launch(&mut book);
        assert!(guard.pending.get().is_none());
        assert_eq!(launched.is_ok(), trigger.is_none());
        assert_eq!(guard.backend.starts, u32::from(trigger.is_none()));
    }
}
