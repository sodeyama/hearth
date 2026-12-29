use super::*;
use std::sync::mpsc::{Receiver, channel};

struct Pause {
    reached: Receiver<Instant>,
    allow: Sender<()>,
    returned: Receiver<()>,
}

fn stalled(
    guard: MlxGuard<impl FnMut() -> Option<Reading> + Send + 'static>,
) -> (
    MlxGuard<impl FnMut() -> Option<Reading> + Send + 'static>,
    Pause,
) {
    let MlxGuard {
        window,
        timing,
        mut clock,
        ready,
        probe,
    } = guard;
    let (waiting, reached) = channel();
    let (allow, released) = channel();
    let (done, returned) = channel();
    let read = move || {
        let mut result = clock()?;
        if matches!(result.observation, Observation::ReservationLost) {
            waiting.send(Instant::now()).ok()?;
            released.recv_timeout(Duration::from_secs(8)).ok()?;
            result.observation = Observation::Valid;
            done.send(()).ok()?;
        }
        Some(result)
    };
    let guard = MlxGuard {
        window,
        timing,
        clock: read,
        ready,
        probe,
    };
    (
        guard,
        Pause {
            reached,
            allow,
            returned,
        },
    )
}

#[tokio::test]
#[ignore = "requires a pinned local MLX environment and a private GPU"]
async fn mlx_clock_stalls_while_the_input_pipe_is_still_owned() {
    let runner = runner();
    let lease = task();
    let (guard, trial) = setup(None);
    let complete = runner.supervised_write(&lease, guard).await.unwrap();
    assert_eq!(complete.outcome, Outcome::Completed);
    assert!(!trial.control.try_recv().unwrap().interrupt());
    let output = complete.result.unwrap().bytes;
    let score = score_lease(&lease, &output);
    let (guard, trial) = setup(None);
    let complete = runner
        .supervised_score(&score, &output, guard)
        .await
        .unwrap();
    assert_eq!(complete.outcome, Outcome::Completed);
    assert_eq!(complete.result.unwrap().scores.len(), 16);
    assert!(!trial.control.try_recv().unwrap().interrupt());
    let mut sentinel = tokio::process::Command::new("/bin/sleep")
        .arg("360")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    for repeat in 1..=3 {
        for phase in ["load", "generate", "score"] {
            let (guard, trial) = setup(Some(phase));
            let (guard, pause) = stalled(guard);
            let run = if phase == "score" {
                runner
                    .supervised_score(&score, &output, guard)
                    .await
                    .unwrap()
                    .validate(|_| Ok(()))
            } else {
                runner
                    .supervised_write(&lease, guard)
                    .await
                    .unwrap()
                    .validate(|_| Ok(()))
            };
            let exit = Instant::now();
            let marker = trial.marker.try_recv().unwrap();
            let at = pause.reached.try_recv().unwrap();
            assert!(marker <= at && at <= exit);
            assert_eq!(run.outcome, Outcome::Interrupted);
            assert!(run.result.is_err());
            assert!(!trial.control.try_recv().unwrap().interrupt());
            assert!(sentinel.try_wait().unwrap().is_none());
            assert!(pause.returned.try_recv().is_err());
            pause.allow.send(()).unwrap();
            pause.returned.recv_timeout(Duration::from_secs(2)).unwrap();
            eprintln!(
                "mlx clock stalled trial={repeat} phase={phase} dispatch={:?} recovered={:?}",
                at.duration_since(marker),
                exit.duration_since(at)
            );
        }
    }
    sentinel.kill().await.unwrap();
    sentinel.wait().await.unwrap();
}
