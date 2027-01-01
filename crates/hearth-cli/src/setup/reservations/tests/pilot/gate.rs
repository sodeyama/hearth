use super::super::super::managed::{Assignment, ManagedGuard, View};
use super::*;
use hearth_core::execution::Window;
use std::cell::Cell;

mod input;
mod interlock;
mod mlx;
mod outbox;
mod progress;
pub(super) use outbox::lost_acceptance;
mod race;
mod scheduled;

async fn report_ready(home: &Arc<Broker>, node: &Node, sequence: u32) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(home.clone(), listener, async {
        let _ = done.await;
    }));
    let reply = Reporter::new(&url, &node.proof.pairing, key(node.n + 50))
        .unwrap()
        .report(sequence, 0)
        .await
        .unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    assert_eq!(reply.sequence, sequence);
    assert!(!reply.revoked && reply.stop_revision == 0);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ready,
    Off,
    Stale,
    Memory,
    Runtime,
    Lost,
    Wake,
    ControllerStop,
    BookingCancelled,
    Revision,
    Aged,
    Expired,
}

struct Backend<'a> {
    node: &'a Node,
    state: &'a Cell<State>,
    starts: u32,
}

impl Enforcer for Backend<'_> {
    fn host_directory(&self) -> &Path {
        self.node.local.host_directory()
    }
    fn exclusive_pool(&self) -> Option<Pool> {
        self.node.local.exclusive_pool()
    }
    fn live(&self, ticket: Id) -> Option<(Reservation, Sample)> {
        let (r, mut at) = self.node.local.live(ticket)?;
        match self.state.get() {
            State::Lost => return None,
            State::Wake => at.wake_generation += 1,
            State::Aged => {
                at.unix_ms += 45_000;
                at.monotonic_ms += 45_000;
            }
            State::Expired => {
                at.unix_ms += 61_000;
                at.monotonic_ms += 61_000;
            }
            _ => {}
        }
        Some((r, at))
    }
}

impl ManagedGuard for Backend<'_> {
    type Running = Target;
    fn open_view(&self) -> Option<View<'_>> {
        let n = self.node;
        (self.state.get() != State::Off).then_some(View {
            registration: &n.proof,
            enrolled_ms: n.enrolled,
            consent: &n.consent,
            installed: if self.state.get() == State::Runtime {
                "custom.py"
            } else {
                &n.consent.runtime
            },
            available_gib: if self.state.get() == State::Memory {
                1
            } else {
                n.consent.memory_gib
            },
            local_barrier: if self.state.get() == State::Stale {
                2
            } else {
                1
            },
            stop_revision: u32::from(self.state.get() == State::Revision),
        })
    }
    fn start_fixed(
        &mut self,
        target: Target,
        mut window: Window,
        job: &ApprovedJob,
        task: &hearth_client::managed::Task,
    ) -> Result<Target> {
        assert!(job.covers(task));
        assert!(window.start(self.node.local.at));
        self.starts += 1;
        Ok(target)
    }
}

#[tokio::test]
async fn a_veto_before_inputs_or_at_the_last_boundary_never_starts_a_unit() {
    for before_inputs in [false, true] {
        for state in [
            State::Off,
            State::Stale,
            State::Memory,
            State::Runtime,
            State::Lost,
            State::Wake,
            State::ControllerStop,
            State::Expired,
            State::Ready,
        ] {
            let mut lab = Pilot::open(1).await;
            let home = &lab.home;
            let plan = &lab.plan;
            let node = &mut lab.nodes[0];
            let (mut book, held, request, reply) = node.poll(home, plan, 1);
            let reservation = *held.reservation();
            let assignment = Assignment {
                home,
                plan,
                request: &request,
                reply: &reply,
            };
            let status = Cell::new(State::Ready);
            let mut guard = Backend {
                node,
                state: &status,
                starts: 0,
            };
            let veto = || {
                status.set(state);
                if state == State::ControllerStop {
                    home.withdraw_permission(&node.consent.host, &request.poll.body.offer)
                        .unwrap();
                }
            };
            if before_inputs {
                veto();
            }
            let checked = assignment.before_inputs(&mut book, held, &mut guard);
            if before_inputs && state != State::Ready {
                assert!(checked.is_err());
                assert_eq!(guard.starts, 0);
                assert_eq!(book.outstanding().unwrap(), Some(reservation));
                continue;
            }
            let fetch = checked.unwrap();
            assert_eq!(fetch.inputs().id(), plan.order.body.job);
            let inert = fetch.prepare(&mut book, [72; 32]).unwrap();
            if !before_inputs {
                veto();
            }
            let launched = inert.launch(&mut book);
            assert_eq!(launched.is_ok(), state == State::Ready);
            assert_eq!(guard.starts, u32::from(state == State::Ready));
            let retained = Book::open(&guard).unwrap().target(&reservation).unwrap();
            assert_eq!(retained.unit, Some([72; 32]));
            assert_eq!(
                hex::encode(retained.attempt.unwrap()),
                reply.award.unwrap().grant.body.reference()
            );
        }
    }
}

#[tokio::test]
async fn a_newly_signed_registration_or_different_acceptance_time_cannot_replace_the_original() {
    for change_document in [true, false] {
        let mut lab = Pilot::open(1).await;
        let node = &mut lab.nodes[0];
        let (mut book, held, r, d) = node.poll(&lab.home, &lab.plan, 1);
        if change_document {
            let mut changed = node.proof.clone();
            changed.binding.body.id = id(107);
            changed.binding = changed.binding.body.sign(&key(11)).unwrap();
            changed.approval.body.binding = changed.binding.body.reference();
            changed.approval = changed.approval.body.sign(&key(2)).unwrap();
            assert!(
                lab.home
                    .enrollment_time(&node.consent.host, &changed)
                    .is_err()
            );
            node.proof = changed;
        } else {
            node.enrolled -= 1;
        }
        let assignment = Assignment {
            home: &lab.home,
            plan: &lab.plan,
            request: &r,
            reply: &d,
        };
        let mut guard = Backend {
            node,
            state: &Cell::new(State::Ready),
            starts: 0,
        };
        assert!(
            assignment
                .before_inputs(&mut book, held, &mut guard)
                .is_err()
        );
        assert_eq!(guard.starts, 0);
    }
}

#[tokio::test]
async fn an_altered_shard_is_rejected_before_binding_the_hold() {
    let mut lab = Pilot::open(1).await;
    let (mut book, held, r, mut d) = lab.nodes[0].poll(&lab.home, &lab.plan, 1);
    d.award.as_mut().unwrap().task.start += 1;
    let assignment = Assignment {
        home: &lab.home,
        plan: &lab.plan,
        request: &r,
        reply: &d,
    };
    let mut guard = Backend {
        node: &lab.nodes[0],
        state: &Cell::new(State::Ready),
        starts: 0,
    };
    let reservation = *held.reservation();
    assert!(
        assignment
            .before_inputs(&mut book, held, &mut guard)
            .is_err()
    );
    assert_eq!(book.target(&reservation).unwrap().attempt, None);
}
