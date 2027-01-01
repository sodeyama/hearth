use super::*;
use crate::setup::reservations::managed::{Authority, Sealed};
use hearth_client::{device::Device, managed::OwnerRun};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Fetch,
    Launch,
    Input,
}

struct Change<'a> {
    home: &'a Broker,
    change: &'a dyn Fn(),
    step: Step,
    reads: Cell<u8>,
    decisions: Cell<u8>,
    observed: Cell<bool>,
}

impl Change<'_> {
    fn apply(&self, step: Step) {
        if self.step == step {
            assert!(!self.observed.replace(true));
            (self.change)();
        }
    }
}

impl Sealed for Change<'_> {}

impl Authority for Change<'_> {
    fn current(&self, run: OwnerRun<'_>, registration: &Registration) -> Result<(Device, i64)> {
        let current = self.home.current(run, registration)?;
        let read = self.reads.get() + 1;
        self.reads.set(read);
        if read == 2 {
            self.apply(Step::Fetch);
        }
        Ok(current)
    }

    fn authorize<T>(&self, run: OwnerRun<'_>, action: impl FnOnce() -> Result<T>) -> Result<T> {
        self.home.authorize(run, || {
            let turn = self.decisions.get() + 1;
            self.decisions.set(turn);
            self.apply(if turn == 1 { Step::Launch } else { Step::Input });
            action()
        })
    }
}

#[tokio::test]
async fn local_changes_during_controller_checks_block_the_next_transition() {
    let mut mismatches = Vec::new();
    for step in [Step::Fetch, Step::Launch, Step::Input] {
        let cancelled = (step == Step::Fetch).then_some(State::BookingCancelled);
        for next in [
            State::Ready,
            State::Off,
            State::Stale,
            State::Revision,
            State::Runtime,
            State::Memory,
            State::Lost,
            State::Wake,
            State::Aged,
            State::Expired,
        ]
        .into_iter()
        .chain(cancelled)
        {
            let mut lab = Pilot::open(1).await;
            let node = &mut lab.nodes[0];
            let reservation = node.proposal(1, 300_000);
            let mut source = node.local.clone();
            source.observed = Some(reservation);
            source.at.unix_ms = reservation.begins_ms;
            source.at.monotonic_ms = 0;
            let mut arbiter = Book::open(&source).unwrap();
            arbiter.install_schedule().unwrap();
            arbiter
                .schedule(reservation.holder)
                .unwrap()
                .grant(reservation, source.at, BUDGET)
                .unwrap();
            let offer = lab.plan.offers[0].body.reference();
            let (mut book, held, request) = node.take(offer, 1, reservation, &source);
            let reply = lab.home.poll_managed(&request).unwrap();
            node.confirm(&lab.plan, &request, &reply);
            if next == State::Aged {
                let permit = &reply.award.as_ref().unwrap().permit.body;
                assert!(node.local.at.unix_ms + 45_000 + 7_000 < permit.expires);
            }
            let state = Cell::new(State::Ready);
            let home = Change {
                home: &lab.home,
                change: &|| {
                    if next == State::BookingCancelled {
                        let mut other = Book::open(&source).unwrap();
                        other
                            .schedule(reservation.holder)
                            .unwrap()
                            .cancel(reservation)
                            .unwrap();
                    } else {
                        state.set(next);
                    }
                },
                step,
                reads: Cell::new(0),
                decisions: Cell::new(0),
                observed: Cell::new(false),
            };
            let assignment = || Assignment {
                home: &home,
                plan: &lab.plan,
                request: &request,
                reply: &reply,
            };
            let mut guard = Backend {
                node,
                state: &state,
                starts: 0,
            };
            let unit = [70; 32];
            let mut inputs = 0;
            let result = (|| {
                let fetch = assignment().before_inputs(&mut book, held, &mut guard)?;
                if step == Step::Fetch {
                    assert_eq!(fetch.inputs().id(), lab.plan.order.body.job);
                    return Ok(());
                }
                let target = fetch.prepare(&mut book, unit)?.launch(&mut book)?;
                if step == Step::Input {
                    assignment().under_hold(&mut book, &guard, target, |_, id| {
                        assert_eq!(unit, id);
                        inputs += 1;
                        Ok(())
                    })?;
                }
                Ok::<_, Fault>(())
            })();
            assert!(home.observed.get(), "{step:?} {next:?}");
            let ok = next == State::Ready;
            let starts = step == Step::Input || step == Step::Launch && ok;
            if result.is_ok() != ok
                || guard.starts != u32::from(starts)
                || inputs != u32::from(step == Step::Input && ok)
            {
                mismatches.push((step, next, result, guard.starts, inputs));
            }
            let retained = Book::open(&node.local).unwrap();
            assert_eq!(retained.outstanding().unwrap(), Some(reservation));
            let record = retained.target(&reservation).unwrap();
            assert_eq!(record.unit, (step != Step::Fetch).then_some(unit));
            assert_eq!(
                record.attempt.map(hex::encode),
                Some(reply.award.unwrap().grant.body.reference())
            );
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
}
