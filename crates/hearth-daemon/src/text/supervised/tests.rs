mod disconnect;
mod stall;
use super::*;
use chrono::{Duration as Delta, Utc};
use hearth_core::{
    execution::{Limits, Observation, Permit, Sample},
    load_manifest,
};
use std::time::Instant;
use std::{
    num::NonZeroU64,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

enum Demand {
    Lost,
    Combined,
    Drain,
}

pub(super) struct Probe {
    action: Demand,
    pub(super) phase: &'static str,
    started: Sender<Instant>,
    cancelled: Arc<AtomicBool>,
}

pub(super) async fn observe(
    mut error: ChildStderr,
    probe: Option<Probe>,
    control: &Control,
) -> String {
    let Some(probe) = probe else {
        return tail(error).await;
    };
    let marker = b"\nhearth:measured-phase\n";
    let mut last = vec![];
    let mut buf = [0; 1024];
    while let Ok(read @ 1..) = error.read(&mut buf).await {
        last.extend_from_slice(&buf[..read]);
        if last.windows(marker.len()).any(|w| w == marker) {
            let now = Instant::now();
            match probe.action {
                Demand::Drain => assert!(control.finish()),
                Demand::Lost => probe.cancelled.store(true, Ordering::Release),
                Demand::Combined => {
                    probe.cancelled.store(true, Ordering::Release);
                    control.interrupt();
                }
            }
            let _ = probe.started.send(now);
            break;
        }
        let skip = last.len().saturating_sub(marker.len());
        last.drain(..skip);
    }
    tail(error).await
}

pub(super) fn task() -> Lease {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/gsm-hard-small.hearth.toml");
    let mut workload = load_manifest(path).unwrap().workload;
    workload.params.insert("max_tokens".to_string(), 64.into());
    Lease {
        lease_id: "local".into(),
        job_id: "isolated".into(),
        shard_index: 0,
        items_start: 0,
        items_end: 4,
        runtime: MlxRuntime::reference(),
        workload,
        output_to_score: None,
        completions_to_score: vec![],
        max_output_bytes: hearth_client::api::MAX_OUTPUT_BYTES,
        quoted_ncu: 1.0,
        expires_at: Utc::now() + Delta::hours(1),
    }
}

pub(super) struct Trial {
    control: mpsc::Receiver<Control>,
    marker: mpsc::Receiver<Instant>,
}

pub(super) fn setup(
    phase: Option<&'static str>,
) -> (
    MlxGuard<impl FnMut() -> Option<Reading> + Send + 'static>,
    Trial,
) {
    let (ready, control) = mpsc::channel();
    let (started, marker) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let probe = phase.map(|phase| Probe {
        action: Demand::Lost,
        phase,
        started,
        cancelled: cancelled.clone(),
    });
    let baseline = Instant::now();
    let unix = Utc::now().timestamp_millis();
    let sample = Sample {
        unix_ms: unix,
        monotonic_ms: 0,
        error_ms: 20,
        wake_generation: 1,
    };
    let limits = Limits {
        valid_from_ms: unix - 1000,
        lease_end_ms: unix + 60_000,
        consent_end_ms: unix + 60_000,
        policy_end_ms: unix + 60_000,
        reservation_end_ms: Some(unix + 60_000),
        shutdown_ms: NonZeroU64::new(3000).unwrap(),
    };
    let permit = Permit {
        sequence: 1,
        issued_ms: unix - 1000,
        expires_ms: unix + 59_000,
    };
    let window = Window::new(limits, permit, sample).unwrap();
    let clock = move || {
        let taken = Instant::now();
        let observation = if cancelled.load(Ordering::Acquire) {
            Observation::ReservationLost
        } else {
            Observation::Valid
        };
        Some(Reading {
            taken,
            sample: Sample {
                unix_ms: Utc::now().timestamp_millis(),
                monotonic_ms: taken.duration_since(baseline).as_millis() as u64,
                ..sample
            },
            observation,
        })
    };
    let timing = Timing {
        interval: Duration::from_millis(5),
        confirm_within: Duration::from_secs(2),
    };
    (
        MlxGuard {
            window,
            clock,
            timing,
            ready,
            probe,
        },
        Trial { marker, control },
    )
}

fn runner() -> TextRunner<MlxRuntime> {
    let data = PathBuf::from(std::env::var_os("HEARTH_WORKER_DATA").unwrap());
    TextRunner::new(
        MlxRuntime::new(&data),
        InputStore::new(data).unwrap(),
        8 << 30,
    )
}

#[tokio::test]
async fn no_input_access_after_loss_of_local_authority() {
    let dir = tempfile::tempdir().unwrap();
    let runner = TextRunner::new(
        MlxRuntime::new(dir.path()),
        InputStore::new(dir.path().to_path_buf()).unwrap(),
        8 << 30,
    );
    let (mut guard, trial) = setup(Some("load"));
    guard
        .probe
        .as_mut()
        .unwrap()
        .cancelled
        .store(true, Ordering::Release);
    let err = runner.supervised_write(&task(), guard).await.err().unwrap();
    assert!(err.0.contains("no live local execution window"));
    assert!(trial.control.try_recv().is_err());
}

fn score_lease(lease: &Lease, output: &[u8]) -> Lease {
    Lease {
        completions_to_score: (0..16).collect(),
        output_to_score: Some(hearth_client::auth::sha256_hex(output)),
        ..lease.clone()
    }
}

#[test]
fn roles_expiry_and_output_limits_are_rechecked_before_fetching() {
    let writer = task();
    let output = b"for the scorer";
    let scorer = score_lease(&writer, output);
    let (guard, _) = setup(None);
    let check = |lease: &Lease, bytes: Option<&[u8]>| check_lease(lease, &guard.window, bytes);
    check(&writer, None).unwrap();
    check(&scorer, Some(output)).unwrap();
    assert!(check(&writer, Some(output)).is_err());
    assert!(check(&scorer, None).is_err());
    assert!(check(&scorer, Some(b"other")).is_err());
    for wrong in [
        Lease {
            expires_at: Utc::now(),
            ..scorer.clone()
        },
        Lease {
            items_end: 0,
            ..scorer.clone()
        },
        Lease {
            runtime: "different".into(),
            ..scorer.clone()
        },
        Lease {
            max_output_bytes: output.len() - 1,
            ..scorer.clone()
        },
        Lease {
            completions_to_score: vec![1, 1],
            ..scorer.clone()
        },
        Lease {
            completions_to_score: vec![2, 1],
            ..scorer.clone()
        },
    ] {
        assert!(check(&wrong, Some(output)).is_err())
    }
}

#[tokio::test]
#[ignore = "requires the pinned MLX environment and a local GPU"]
async fn stop_the_exact_runtime_in_each_phase() {
    let runner = runner();
    let lease = task();
    let (guard, trial) = setup(None);
    let result = runner.supervised_write(&lease, guard).await.unwrap();
    assert_eq!(result.outcome, Outcome::Completed);
    assert!(!trial.control.recv().unwrap().interrupt());
    let output = result.result.unwrap().bytes;
    let score = score_lease(&lease, &output);
    let (guard, trial) = setup(None);
    let result = runner
        .supervised_score(&score, &output, guard)
        .await
        .unwrap();
    assert_eq!(result.outcome, Outcome::Completed);
    assert_eq!(result.result.unwrap().scores.len(), 16);
    assert!(!trial.control.recv().unwrap().interrupt());
    let mut other = Command::new("/bin/sleep").arg("180").spawn().unwrap();
    let mut measurements = vec![];
    for phase in ["load", "generate", "score"] {
        let (guard, trial) = setup(Some(phase));
        let result = if phase == "score" {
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
        let elapsed = trial.marker.try_recv().ok().map(|t| t.elapsed());
        let ended = trial
            .control
            .try_recv()
            .is_ok_and(|control| !control.interrupt());
        let isolated = other.try_wait().unwrap().is_none();
        measurements.push((
            phase,
            elapsed,
            result.outcome,
            result.result.is_err(),
            ended,
            isolated,
        ));
    }
    let _ = other.kill();
    other.wait().unwrap();
    for entry in measurements {
        eprintln!("phase observation: {entry:?}");
        assert!(matches!(
            entry,
            (_, Some(_), Outcome::Interrupted, true, true, true)
        ));
    }
}

#[tokio::test]
#[ignore = "requires exclusive access to an Apple silicon test host, the fixed model and the smoke dataset"]
async fn matching_mlx_calibration_reaps_each_phase_without_delivering_partial_answers() {
    let runner = runner();
    let lease = calibration_lease(MlxRuntime::reference());
    let mut output = Vec::new();
    for drain in [false, true] {
        let (mut guard, trial) = setup(drain.then_some("load"));
        if let Some(probe) = guard.probe.as_mut() {
            probe.action = Demand::Drain;
        }
        let began = Instant::now();
        let result = runner.supervised_write(&lease, guard).await.unwrap();
        let elapsed = began.elapsed();
        assert_eq!(result.outcome, Outcome::Completed);
        assert_eq!(trial.marker.try_recv().is_ok(), drain);
        assert!(!trial.control.try_recv().unwrap().interrupt());
        let bytes = result.result.unwrap().bytes;
        assert_eq!(bytes.iter().filter(|&&b| b == b'\n').count(), 4);
        eprintln!("mlx baseline drain={drain} elapsed={elapsed:?}");
        if !drain {
            output = bytes;
        }
    }

    let score = Lease {
        completions_to_score: (0..4).collect(),
        output_to_score: Some(hearth_client::auth::sha256_hex(&output)),
        ..lease.clone()
    };
    let (guard, trial) = setup(None);
    let scored = runner
        .supervised_score(&score, &output, guard)
        .await
        .unwrap();
    assert_eq!(scored.outcome, Outcome::Completed);
    assert_eq!(scored.result.unwrap().scores.len(), 4);
    assert!(!trial.control.try_recv().unwrap().interrupt());
    for round in 0..3 {
        for phase in ["load", "generate", "score"] {
            let (mut guard, trial) = setup(Some(phase));
            let combined = round == 2;
            if combined {
                guard.probe.as_mut().unwrap().action = Demand::Combined;
            }
            let began = Instant::now();
            let result = if phase == "score" {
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
            let ended = Instant::now();
            let elapsed = ended.duration_since(began);
            let stop = ended.duration_since(trial.marker.try_recv().unwrap());
            assert_eq!(result.outcome, Outcome::Interrupted);
            assert!(result.result.is_err());
            assert!(!trial.control.try_recv().unwrap().interrupt());
            assert!(stop < Duration::from_secs(2));
            eprintln!("mlx phase={phase} combined={combined} elapsed={elapsed:?} stop={stop:?}");
        }
    }
}
