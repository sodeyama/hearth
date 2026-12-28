use super::{
    allocation::{Failure, Request},
    journal::time,
    outbox::Outbox,
    registry::{Lab, START},
    reservation::Token,
    wire::id,
    worker::Worker,
};
use hearth_client::device::{Command, Scope};

#[derive(Debug, Clone, Copy)]
enum Loss {
    Stop,
    Emergency,
    Restart,
    Replacement,
    Reservation,
    Suspension,
    Revocation,
    Expiry,
    Stale,
    Partition,
}

#[test]
fn a_change_between_issue_launch_and_first_delivery_blocks_success() {
    use Loss::*;
    for loss in [
        Stop,
        Emergency,
        Restart,
        Replacement,
        Reservation,
        Suspension,
        Revocation,
        Expiry,
        Stale,
        Partition,
    ] {
        for after_launch in [false, true] {
            let mut home = Lab::new();
            let before = home.accounts();
            let mut worker = Worker::enroll(&home, 1, 1, 1, START);
            let now = time(0);
            let offer = home.consent(&mut worker, 1, 1, now);
            let job = home.order(1, &[&offer], now);
            home.submit(&job, now).unwrap();
            let token = Token::new(1, &offer, 1, now, time(60));
            assert!(home.reserve(&token, now));
            let request = Request::new(&token, &job, 0);
            let grant = home.allocate(&request, now).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let spool = Outbox::open(&dir.path().join("device.db"));
            if after_launch {
                spool.run(&worker, &home, &grant, now).unwrap();
            }
            let t = match loss {
                Expiry => time(60),
                Stale => time(45),
                _ => now,
            };
            match loss {
                Stop => {
                    home.control(
                        Command::Stop {
                            scope: Scope::All,
                            request_id: id(90),
                        },
                        START,
                    );
                }
                Emergency => {
                    worker.emergency(&home, t);
                    worker.unlock(&home, t);
                }
                Restart => {
                    home.restart(t);
                    assert!(home.reconcile(t));
                }
                Replacement => worker.replace_instance(&home, id(99), t),
                Reservation => home.lose(&token.id, t).unwrap(),
                Suspension => {
                    home.suspend(true, t);
                    home.suspend(false, t);
                }
                Revocation => {
                    home.control(
                        Command::Revoke {
                            target: offer.body.target.clone(),
                        },
                        START,
                    );
                    let mut current = Worker::enroll(&home, 1, 2, 2, START);
                    home.consent(&mut current, 2, 1, now);
                }
                Expiry => {
                    worker.report(&home, t.wall).unwrap();
                }
                Stale => (),
                Partition => home.interrupt(t),
            }
            if after_launch && matches!(loss, Restart) {
                let ack = spool.send(&worker, &home, &token.lease, t).unwrap();
                assert!(spool.confirm(&worker, &token.lease, &ack));
                assert_eq!(home.snapshot().results.len(), 1);
                assert_eq!(home.accounts(), before);
                continue;
            }
            if after_launch {
                assert!(
                    spool.send(&worker, &home, &token.lease, t).is_none(),
                    "{loss:?}"
                );
                assert_eq!(spool.queued(), 1);
            } else {
                assert!(spool.run(&worker, &home, &grant, t).is_none(), "{loss:?}");
                assert_eq!(spool.queued(), 0);
            }
            if matches!(loss, Partition) {
                assert!(home.reconcile(t))
            }
            assert_eq!(home.allocate(&request, t), Ok(grant));
            assert_eq!(home.snapshot().claims.len(), usize::from(after_launch));
            assert!(home.snapshot().results.is_empty());
            assert_eq!(home.accounts(), before);
        }
    }
}

#[test]
fn member_limits_span_jobs_and_are_not_released_on_a_reservation_loss() {
    let mut lab = Lab::new();
    lab.broker.config.policy.max_leases_per_worker = 1;
    let mut a = Worker::enroll(&lab, 1, 1, 1, START);
    let mut b = Worker::enroll(&lab, 2, 1, 2, START);
    let now = time(0);
    let first = lab.consent(&mut a, 1, 1, now);
    let second = lab.consent(&mut b, 2, 2, now);
    let x = lab.order(1, &[&first], now);
    let y = lab.order(2, &[&second], now);
    lab.submit(&x, now).unwrap();
    lab.submit(&y, now).unwrap();
    let held = Token::new(1, &first, 1, now, time(5));
    let refused = Token::new(2, &second, 2, now, time(5));
    assert!(lab.reserve(&held, now) && lab.reserve(&refused, now));
    lab.allocate(&Request::new(&held, &x, 0), now).unwrap();
    lab.lose(&held.id, now).unwrap();
    assert_eq!(
        lab.allocate(&Request::new(&refused, &y, 0), now),
        Err(Failure::Refused)
    );
    let retry = Token::new(3, &second, 2, time(5), time(10));
    assert!(lab.reserve(&retry, time(5)));
    assert!(lab.allocate(&Request::new(&retry, &y, 0), time(5)).is_ok());
}
