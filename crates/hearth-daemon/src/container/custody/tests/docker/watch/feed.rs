use super::*;
use hearth_core::execution::ReservationFeed;

const SILENCE_MS: u64 = 800;

fn at(ms: u64) -> Sample {
    Sample {
        monotonic_ms: ms,
        unix_ms: 100_000 + ms as i64,
        error_ms: 0,
        wake_generation: 1,
    }
}

fn follow(m: Monitor) -> (Watch, ReservationFeed, Instant) {
    let start = Instant::now();
    let expiry = 130_000;
    let mut w = Window::new(
        Limits {
            valid_from_ms: 99_000,
            lease_end_ms: expiry,
            consent_end_ms: expiry,
            policy_end_ms: expiry,
            reservation_end_ms: Some(125_000),
            shutdown_ms: NonZeroU64::new(9_000).unwrap(),
        },
        Permit {
            sequence: 1,
            issued_ms: 99_000,
            expires_ms: expiry,
        },
        at(0),
    )
    .unwrap();
    let feed = w
        .monitor_reservation(at(0), NonZeroU64::new(SILENCE_MS).unwrap())
        .unwrap();
    assert!(w.start(at(0)));
    let watch = watchdog::watch(
        m,
        w,
        move || {
            let taken = Instant::now();
            let ms = taken.duration_since(start).as_millis() as u64;
            Some(Reading {
                taken,
                sample: at(ms),
                observation: Observation::Valid,
            })
        },
        Timing {
            interval: Duration::from_millis(10),
            confirm_within: Duration::from_secs(8),
        },
    )
    .unwrap();
    (watch, feed, start)
}

#[tokio::test]
#[ignore = "requires a local Docker engine and a pinned CPU fixture image"]
async fn a_stalled_or_dropped_booking_reader_stops_its_container_but_not_a_fresh_neighbor()
-> io::Result<()> {
    let lab = Lab::new()?;
    let name = || crate::random_id().map(|s| format!("hearth-feed-{s}"));
    let control = lab.prepare(&name()?, true).await?;
    let lost = lab.prepare(&name()?, false).await?;
    let stale = lab.prepare(&name()?, false).await?;
    let engine = &lab.engine;
    lab.run(&control).await?;
    let (monitor, proof) = engine.monitor_running(&control).await?;
    let (healthy, mut feed, origin) = follow(monitor);
    let updates = tokio::task::spawn_blocking(move || {
        let mut refreshed = 0;
        for _ in 0..130 {
            std::thread::sleep(Duration::from_millis(100));
            let ms = origin.elapsed().as_millis() as u64;
            if !feed.refresh(at(ms)) {
                break;
            }
            refreshed = ms;
        }
        refreshed
    });
    for (target, disconnected) in [(&lost, true), (&stale, false)] {
        lab.run(target).await?;
        let (m, witness) = engine.monitor_running(target).await?;
        let (watch, mut source, start) = follow(m);
        sleep(Duration::from_millis(120)).await;
        let last = start.elapsed().as_millis() as u64;
        assert!(source.refresh(at(last)));
        let mut handle = Some(source);
        let decision = if disconnected {
            let now = Instant::now();
            drop(handle.take());
            now
        } else {
            start + Duration::from_millis(last + SILENCE_MS)
        };
        let outcome = wait(watch).await;
        let seen = Instant::now();
        let exit = witness.exit().unwrap().clone();
        assert_eq!(engine.exit(target).await?.as_ref(), Some(&exit));
        lab.finish(target, exit.clone()).await?;
        assert_eq!(outcome, Outcome::Interrupted);
        assert_eq!(
            exit.status(),
            State::Exited {
                code: 137,
                oom: false
            }
        );
        assert!(seen >= decision);
        let delay = seen.duration_since(decision);
        assert!(delay < Duration::from_secs(9));
        eprintln!("booking disconnect={disconnected} at {last} ms, exit after {delay:?}");
        if let Some(stalled) = handle.as_mut() {
            assert!(!stalled.refresh(at(start.elapsed().as_millis() as u64)));
        }
        if disconnected {
            assert_eq!(engine.state(&control).await?, State::Running);
        }
    }
    let outcome = wait(healthy).await;
    let refreshed = updates.await.unwrap();
    let exit = proof.exit().unwrap().clone();
    lab.finish(&control, exit.clone()).await?;
    assert_eq!(outcome, Outcome::Completed);
    assert_eq!(
        exit.status(),
        State::Exited {
            code: 0,
            oom: false
        }
    );
    assert!(refreshed > 2 * SILENCE_MS);
    eprintln!("healthy booking refreshed through {refreshed} ms");
    Ok(())
}
