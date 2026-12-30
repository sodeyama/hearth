use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn frame() -> io::Result<Vec<u8>> {
    let sample = Sample {
        unix_ms: 100_000,
        monotonic_ms: 0,
        error_ms: 0,
        wake_generation: 1,
    };
    let limits = Limits {
        valid_from_ms: 99_000,
        lease_end_ms: 159_000,
        consent_end_ms: 159_000,
        policy_end_ms: 159_000,
        reservation_end_ms: Some(109_000),
        shutdown_ms: NonZeroU64::new(5000).unwrap(),
    };
    let permit = Permit {
        sequence: 1,
        issued_ms: 99_000,
        expires_ms: 159_000,
    };
    let mut window = Window::new(limits, permit, sample).unwrap();
    let mut clock = || {
        Some(Reading {
            sample,
            taken: Instant::now(),
            observation: Observation::Valid,
        })
    };
    let timing = Timing {
        interval: Duration::from_millis(10),
        confirm_within: Duration::from_secs(4),
    };
    let first = watchdog::Boundaries::checked(&mut window, timing, &mut clock, None);
    let bound =
        watchdog::Boundaries::checked(&mut window, timing, &mut clock, Some(first.unwrap()))
            .unwrap();
    assert_eq!(window.cutoff_ms(), 4000);
    let mut data = vec![];
    bound.frame_driver(&mut data).ok_or_else(unknown)?;
    data.extend_from_slice(b"{}\n");
    Ok(data)
}

async fn abandon(lab: &Lab, unit: &Unit) -> io::Result<Instant> {
    let start = Instant::now();
    let bytes = frame()?;
    let mut client = lab
        .engine
        .command("start")?
        .args(["--attach", "--interactive", &unit.id()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = client.stdin.take().ok_or_else(unknown)?;
    let mut output = client.stdout.take().ok_or_else(unknown)?;
    let ready = async {
        input.write_all(&bytes).await?;
        let mut ack = [0; 6];
        output.read_exact(&mut ack).await?;
        if &ack != b"armed\n" || lab.engine.state(unit).await? != State::Running {
            return Err(unknown());
        }
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(3), ready).await??;
    client.start_kill()?;
    assert!(!client.wait().await?.success());
    assert_eq!(lab.engine.state(unit).await?, State::Running);
    Ok(start)
}

#[tokio::test]
#[ignore = "requires the pinned local vLLM image with Python, CPU only"]
async fn the_driver_limit_survives_losing_both_client_and_engine_observer() -> io::Result<()> {
    let lab = Lab::new()?;
    let program = format!(
        "{}\nprint('armed', flush=True)\ntime.sleep(120)",
        watchdog::deadline::ARM
    );
    let name = format!("hearth-alarm-{}", crate::random_id()?);
    let args = ["python3", "-I", "-B", "-c", &program];
    let unit = lab
        .bounded(&name, &args, crate::custody::prepare::FIXED_SECONDS)
        .await?;
    let start = abandon(&lab, &unit).await?;
    let socket = lab.dir.path().join("unreachable.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket)?;
    let unavailable = LocalEngine::open(&socket)?;
    fs::rename(&socket, lab.dir.path().join("gone"))?;
    drop(listener);
    let (m, w, task) = crate::custody::monitor::disconnected(unavailable, unit.clone());
    let watch = guarded(m, true, false, Arc::default());
    let actual = async {
        while start.elapsed() < Duration::from_secs(8) {
            if let Some(exit) = lab.engine.exit(&unit).await? {
                return Ok::<_, io::Error>((exit, start.elapsed()));
            }
            sleep(Duration::from_millis(80)).await;
        }
        Err(unknown())
    };
    let (outcome, observation) = tokio::join!(wait(watch), actual);
    task.await.unwrap();
    let (exit, elapsed) = match observation {
        Ok(pair) => pair,
        Err(err) => {
            let stopped = lab.engine.interrupt(&unit).await?;
            lab.finish(&unit, stopped).await?;
            return Err(err);
        }
    };
    let state = exit.status();
    eprintln!("local limit with both paths lost: {elapsed:?}, {state:?}, original={outcome:?}");
    lab.finish(&unit, exit).await?;
    assert!((Duration::from_secs(3)..Duration::from_secs(9)).contains(&elapsed));
    assert_eq!(
        state,
        State::Exited {
            code: 142,
            oom: false
        }
    );
    assert_eq!(outcome, Outcome::Unconfirmed);
    assert!(w.confirmed(outcome).is_none());
    assert!(w.exit().is_none());
    Ok(())
}
