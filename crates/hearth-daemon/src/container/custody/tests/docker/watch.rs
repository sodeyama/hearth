use super::*;
mod feed;
mod limit;
use crate::watchdog::{self, Outcome, Reading, Timing, Watch};
use hearth_core::execution::{Limits, Observation, Permit, Sample, Window};
use std::{
    num::NonZeroU64,
    sync::{Arc, OnceLock},
};

fn guarded(m: Monitor, loss: bool, control: bool, decision: Arc<OnceLock<Instant>>) -> Watch {
    let t = Instant::now();
    let sample = |ms: u64| Sample {
        unix_ms: 100_000 + ms as i64,
        monotonic_ms: ms,
        error_ms: 0,
        wake_generation: 1,
    };
    let reservation = if loss || control { 125_000 } else { 109_400 };
    let expiry = 130_000;
    let limits = Limits {
        valid_from_ms: 99_000,
        lease_end_ms: expiry,
        consent_end_ms: expiry,
        policy_end_ms: expiry,
        reservation_end_ms: Some(reservation),
        shutdown_ms: NonZeroU64::new(9000).unwrap(),
    };
    let permit = Permit {
        sequence: 1,
        issued_ms: 99_000,
        expires_ms: expiry,
    };
    let mut window = Window::new(limits, permit, sample(0)).unwrap();
    assert!(window.start(sample(0)));
    let timing = Timing {
        interval: Duration::from_millis(10),
        confirm_within: Duration::from_secs(8),
    };
    if !loss && !control {
        assert_eq!(window.cutoff_ms(), 400);
        decision.set(t + Duration::from_millis(400)).unwrap();
    }
    watchdog::watch(
        m,
        window,
        move || {
            let taken = Instant::now();
            let ms = taken.duration_since(t).as_millis() as u64;
            let observation = if loss && ms >= 250 {
                decision.get_or_init(|| taken);
                Observation::ReservationLost
            } else if control {
                Observation::BrokerOffline
            } else {
                Observation::Valid
            };
            Some(Reading {
                taken,
                sample: sample(ms),
                observation,
            })
        },
        timing,
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "requires a local Docker engine and a pinned CPU fixture image"]
async fn a_veto_before_the_client_starts_tracks_a_late_container() -> io::Result<()> {
    let lab = Lab::new()?;
    for late in [true, false] {
        let name = format!("hearth-delayed-{}", crate::random_id()?);
        let target = lab.prepare(&name, false).await?;
        let (monitor, witness) = lab.engine.monitor_starting(&target)?;
        let watch = guarded(monitor, false, true, Arc::default());
        assert!(!witness.observed_running());
        if late {
            assert!(watch.control().interrupt());
            sleep(Duration::from_millis(500)).await;
            assert!(!watch.finished());
            assert!(witness.exit().is_none());
        }
        let id = target.id();
        let reply = lab
            .engine
            .reply(lab.engine.command("start")?.arg(&id))
            .await?;
        assert_eq!(line(&reply)?, id);
        if !late {
            for _ in 0..120 {
                if witness.observed_running() {
                    break;
                }
                sleep(Duration::from_millis(25)).await;
            }
            assert!(witness.observed_running());
            assert!(watch.control().interrupt());
        }
        assert_eq!(wait(watch).await, Outcome::Interrupted);
        assert!(!witness.observed_running());
        let stopped = witness.exit().unwrap().clone();
        assert_eq!(
            stopped.status(),
            State::Exited {
                code: 137,
                oom: false
            }
        );
        lab.finish(&target, stopped).await?;
    }
    Ok(())
}

async fn wait(watch: Watch) -> Outcome {
    tokio::task::spawn_blocking(move || watch.wait())
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires a local Docker engine and a pinned CPU fixture image"]
async fn a_lost_engine_observer_still_has_an_independent_stop_path() -> io::Result<()> {
    let lab = Lab::new()?;
    let name = format!("hearth-observer-{}", crate::random_id()?);
    let target = lab.prepare(&name, false).await?;
    lab.run(&target).await?;
    let (monitor, witness, observer) =
        crate::custody::monitor::disconnected(lab.engine.clone(), target.clone());
    let watch = guarded(monitor, false, true, Arc::default());
    observer.abort();
    assert!(observer.await.unwrap_err().is_cancelled());
    assert_eq!(wait(watch).await, Outcome::Interrupted);
    let stopped = witness.exit().unwrap().clone();
    assert_eq!(
        stopped.status(),
        State::Exited {
            code: 137,
            oom: false
        }
    );
    lab.finish(&target, stopped).await
}

#[tokio::test]
#[ignore = "requires a local Docker engine and a pinned CPU fixture image"]
async fn losing_the_engine_keeps_a_still_running_container_unconfirmed() -> io::Result<()> {
    let lab = Lab::new()?;
    let name = format!("hearth-lost-{}", crate::random_id()?);
    let ceiling = crate::custody::prepare::FIXED_SECONDS;
    let unit = lab
        .bounded(&name, &["/usr/bin/sleep", "120"], ceiling)
        .await?;
    let launched = Instant::now();
    lab.lose_client(&unit).await?;
    let socket = lab.dir.path().join("test.sock");
    let test = std::os::unix::net::UnixListener::bind(&socket)?;
    let disconnected = LocalEngine::open(&socket)?;
    fs::rename(&socket, lab.dir.path().join("gone"))?;
    drop(test);
    let (m, w, task) = crate::custody::monitor::disconnected(disconnected, unit.clone());
    let watch = guarded(m, true, false, Arc::default());
    let at = Instant::now();
    let outcome = wait(watch).await;
    task.await.unwrap();
    let actual = lab.engine.state(&unit).await?;
    let elapsed = at.elapsed();
    eprintln!("engine loss after {elapsed:?}: {outcome:?} / observed {actual:?}");
    let limit = Duration::from_secs(ceiling.parse().unwrap());
    let mut observed = None;
    for _ in 0..80 {
        if launched.elapsed() >= limit + Duration::from_secs(10) {
            break;
        }
        if let Some(exit) = lab.engine.exit(&unit).await? {
            observed = Some(exit);
            break;
        }
        sleep(Duration::from_secs(1)).await;
    }
    let until_exit = launched.elapsed();
    let Some(exit) = observed else {
        let stopped = lab.engine.interrupt(&unit).await?;
        lab.finish(&unit, stopped).await?;
        return Err(io::Error::other(
            "fixed ceiling did not stop the abandoned CPU fixture",
        ));
    };
    eprintln!(
        "separate engine reconciliation after {until_exit:?}: {:?}",
        exit.status()
    );
    let state = exit.status();
    lab.finish(&unit, exit).await?;
    assert!(until_exit >= limit && until_exit < limit + Duration::from_secs(10));
    assert_eq!(
        state,
        State::Exited {
            code: 137,
            oom: false
        }
    );
    assert!(w.confirmed(outcome).is_none());
    assert_eq!(outcome, Outcome::Unconfirmed);
    assert!(w.exit().is_none());
    assert_eq!(actual, State::Running);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a local Docker engine and a pinned CPU fixture image"]
async fn a_lost_reservation_or_local_cutoff_interrupts_only_its_container() -> io::Result<()> {
    let lab = Lab::new()?;
    let engine = &lab.engine;
    let name = || crate::random_id().map(|suffix| format!("hearth-clock-{suffix}"));
    let control = lab.prepare(&name()?, true).await?;
    lab.run(&control).await?;
    let (m, w) = engine.monitor_running(&control).await?;
    let ongoing = guarded(m, false, true, Arc::default());
    for lost in [true, false] {
        let target = lab.prepare(&name()?, false).await?;
        assert!(engine.monitor_running(&target).await.is_err());
        lab.lose_client(&target).await?;
        let (monitor, witness) = engine.monitor_running(&target).await?;
        let at = Arc::new(OnceLock::new());
        let watch = guarded(monitor, lost, false, at.clone());
        let signal = watch.control();
        assert_eq!(wait(watch).await, Outcome::Interrupted);
        let delay = at.get().unwrap().elapsed();
        eprintln!("reservation_loss={lost} confirmed after {delay:?}");
        assert!(delay < Duration::from_secs(9));
        assert!(!signal.interrupt());
        let stopped = witness.exit().unwrap().clone();
        assert_eq!(
            stopped.status(),
            State::Exited {
                code: 137,
                oom: false
            }
        );
        assert_eq!(engine.exit(&target).await?.as_ref(), Some(&stopped));
        lab.finish(&target, stopped).await?;
        if lost {
            assert_eq!(engine.state(&control).await?, State::Running);
        }
    }
    assert_eq!(wait(ongoing).await, Outcome::Completed);
    let ok = w.exit().unwrap().clone();
    assert_eq!(
        ok.status(),
        State::Exited {
            code: 0,
            oom: false
        }
    );
    lab.finish(&control, ok).await
}
