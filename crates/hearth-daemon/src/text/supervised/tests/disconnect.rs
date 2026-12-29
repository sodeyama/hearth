mod supervisor;
use super::*;
use tokio::time::timeout;

async fn disconnect(
    runtime: &MlxRuntime,
    request: Request<'_>,
    phase: &'static str,
    isolated: bool,
) -> (Duration, u64) {
    let (sandbox, mut cmd, script) = runtime.prepare_single(request.model).unwrap();
    cmd.args(["-c", include_str!("../phase.py"), phase])
        .arg(script);
    let mut payload = serde_json::to_vec(&request).unwrap();
    payload.push(b'\n');
    let side = isolated.then(|| supervisor::Supervisor::attach(&mut cmd));
    let mut unit = Single {
        child: cmd.spawn().unwrap(),
        confinement: Some(sandbox),
    };
    drop(cmd);
    let (mut owner, mut input) = match side {
        Some((child, input)) => (Some(child), input),
        None => (None, unit.child.stdin.take().unwrap()),
    };
    let mut output = unit
        .child
        .stdout
        .take()
        .unwrap()
        .take(request.max_output_bytes() + 1);
    let mut error = unit.child.stderr.take().unwrap();
    let event = async move {
        if isolated {
            input
                .write_all(&u32::try_from(payload.len()).unwrap().to_be_bytes())
                .await
                .unwrap();
        }
        input.write_all(&payload).await.unwrap();
        let marker = b"\nhearth:measured-phase\n";
        let mut previous = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = error.read(&mut buf).await.unwrap();
            if n == 0 {
                return None;
            }
            previous.extend_from_slice(&buf[..n]);
            if previous.windows(marker.len()).any(|s| s == marker) {
                let at = Instant::now();
                if isolated {
                    input.write_all(&[1]).await.unwrap();
                }
                drop(input);
                let _ = tail(error).await;
                return Some(at);
            }
            let skip = previous.len().saturating_sub(marker.len());
            previous.drain(..skip);
        }
    };
    let result = timeout(Duration::from_secs(50), async {
        let mut sink = tokio::io::sink();
        tokio::join!(event, tokio::io::copy(&mut output, &mut sink), async {
            let status = unit.child.wait().await.unwrap();
            (Instant::now(), status)
        })
    })
    .await;
    let Ok((at, written, (end, status))) = result else {
        unit.interrupt().unwrap();
        timeout(Duration::from_secs(5), unit.child.wait())
            .await
            .unwrap()
            .unwrap();
        panic!("lost input did not end this driver");
    };
    unit.confinement.take();
    if let Some(pid) = owner.as_mut() {
        pid.verify().await;
    }
    let start = at.expect("must reach the intended phase");
    assert_eq!(status.code(), Some(1));
    (end.checked_duration_since(start).unwrap(), written.unwrap())
}

#[tokio::test]
#[ignore = "requires a pinned local MLX runtime and an idle Apple GPU"]
async fn mlx_parent_pipe_loss_stops_the_single_driver_without_a_rust_timer() {
    measure(false).await;
}

#[tokio::test]
#[ignore = "requires a pinned local MLX runtime and an idle Apple GPU"]
async fn mlx_simultaneous_supervisor_and_timer_loss_leaves_no_live_driver() {
    measure(true).await;
}

async fn measure(isolated: bool) {
    let runner = runner();
    let lease = task();
    let (guard, trial) = setup(None);
    let result = runner.supervised_write(&lease, guard).await.unwrap();
    assert_eq!(result.outcome, Outcome::Completed);
    assert!(!trial.control.recv().unwrap().interrupt());
    let generated = result.result.unwrap().bytes;
    let judge = score_lease(&lease, &generated);
    let writer = runner.prepare(&lease).await.unwrap();
    let scorer = runner.prepare(&judge).await.unwrap();
    let (all, _) = scorer.encoder(&judge).check(&generated).unwrap();
    let choices = pick(all, &judge.completions_to_score).unwrap();
    let mut sentinel = tokio::process::Command::new("/bin/sleep")
        .arg("540")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    for phase in ["load", "generate", "score"] {
        for trial in 1..=3 {
            let work = if phase == "score" {
                scorer.request(&judge, Some(&choices))
            } else {
                writer.request(&lease, None)
            };
            let (delay, discarded) = disconnect(&runner.runtime, work, phase, isolated).await;
            assert!(sentinel.try_wait().unwrap().is_none());
            eprintln!(
                "local stdin loss isolated={isolated} trial={trial} phase={phase} reaped={delay:?} discarded_bytes={discarded}"
            );
            assert!(delay < Duration::from_secs(3));
            assert_eq!(discarded, 0);
        }
    }
    sentinel.kill().await.unwrap();
}
