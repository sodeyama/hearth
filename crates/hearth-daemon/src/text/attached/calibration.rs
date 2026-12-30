use super::*;
use crate::custody::{Binding, State};
use hearth_core::{
    execution::{Limits, Observation, Permit, Sample},
    load_manifest,
};
use std::{
    num::NonZeroU64,
    os::unix::fs::PermissionsExt,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const TIMING: Timing = Timing {
    interval: Duration::from_millis(10),
    confirm_within: Duration::from_secs(6),
};
const GIB: u64 = 12;

struct Lab {
    engine: LocalEngine,
    runner: TextRunner<VllmRuntime>,
    log: PathBuf,
}

impl Lab {
    fn open() -> Self {
        let data = PathBuf::from(std::env::var_os("HEARTH_WORKER_DATA").unwrap())
            .canonicalize()
            .unwrap();
        let socket = PathBuf::from(std::env::var_os("HEARTH_TEST_DOCKER_SOCKET").unwrap());
        let runtime = VllmRuntime::new(&data, GIB as u32);
        let log = data.join(format!("probe-{}", crate::random_id().unwrap()));
        fs::create_dir(&log).unwrap();
        fs::set_permissions(&log, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            engine: LocalEngine::open(&socket).unwrap(),
            runner: TextRunner::new(runtime, InputStore::new(data).unwrap(), GIB << 30),
            log,
        }
    }

    async fn exercise(
        &self,
        phase: Option<&'static str>,
        completions: Option<&[Completion]>,
        both: bool,
    ) -> Vec<u8> {
        let mut task = work();
        if let Some(texts) = completions {
            task.completions_to_score = (0..texts.len() as u32).collect();
        }
        let shard = self.runner.prepare(&task).await.unwrap();
        let mut request = shard.request(&task, completions);
        request.model = Path::new("/model");
        let mut bytes = serde_json::to_vec(&request).unwrap();
        bytes.push(b'\n');
        let sample = Sample {
            unix_ms: chrono::Utc::now().timestamp_millis(),
            monotonic_ms: 0,
            error_ms: 30,
            wake_generation: 1,
        };
        let began = Instant::now();
        let ends = sample.unix_ms + 59_000;
        let issued = sample.unix_ms - 1000;
        let mut window = Window::new(
            Limits {
                valid_from_ms: issued,
                lease_end_ms: ends,
                consent_end_ms: ends,
                policy_end_ms: ends,
                reservation_end_ms: Some(ends),
                shutdown_ms: NonZeroU64::new(8000).unwrap(),
            },
            Permit {
                sequence: 1,
                issued_ms: issued,
                expires_ms: ends,
            },
            sample,
        )
        .unwrap();
        let marker = Arc::new(OnceLock::<Instant>::new());
        let seen = marker.clone();
        let mut clock = move || {
            let taken = Instant::now();
            let observation = if seen.get().is_some() {
                Observation::ReservationLost
            } else {
                Observation::Valid
            };
            Some(Reading {
                taken,
                sample: Sample {
                    unix_ms: chrono::Utc::now().timestamp_millis(),
                    monotonic_ms: taken.duration_since(began).as_millis() as u64,
                    ..sample
                },
                observation,
            })
        };
        let limits = Boundaries::checked(&mut window, TIMING, &mut clock, None).unwrap();
        let random = || Sha256::digest(crate::random_id().unwrap().as_bytes()).into();
        let binding = Binding::new(random(), random(), random()).unwrap();
        let unit = self
            .runner
            .runtime
            .calibration(&self.engine, &shard.model, binding, phase)
            .await
            .unwrap();
        let path = self.log.join(unit.id());
        fs::write(&path, binding.label()).unwrap();
        fs::File::open(&path).unwrap().sync_all().unwrap();
        fs::File::open(&self.log).unwrap().sync_all().unwrap();
        eprintln!("fixed trial {:?} / {}", phase, unit.id());
        let bounds = Boundaries::checked(&mut window, TIMING, &mut clock, Some(limits)).unwrap();
        let mut active = self
            .engine
            .attach(&unit, window, bounds, TIMING, clock)
            .unwrap();
        let control = active.control();
        if phase.is_some() {
            let exposed = marker.clone();
            let emergency = control.clone();
            active.at_phase = Some(Box::new(move || {
                exposed.set(Instant::now()).unwrap();
                if both {
                    emergency.interrupt();
                }
            }));
        }
        let running = active.running().await;
        let accepted = running && active.authorize();
        let decision = async {
            if phase.is_none() && both {
                tokio::time::sleep(Duration::from_secs(2)).await;
                assert!(control.finish());
            }
        };
        let (run, ()) = tokio::join!(active.collect(bytes, request.max_output_bytes()), decision);
        let elapsed = began.elapsed();
        let delay = marker.get().map(Instant::elapsed);
        eprintln!(
            "phase={phase:?} combined={both} state={:?} elapsed={elapsed:?} stop={delay:?}",
            run.outcome
        );
        let record = run.exit.expect("unconfirmed unit: retain in quarantine");
        assert_eq!(
            self.engine.exit(&unit).await.unwrap().as_ref(),
            Some(&record)
        );
        let saved = unit.retain(&self.log, record.clone()).unwrap();
        self.engine.remove(&unit, &saved).await.unwrap();
        saved.verify(&unit).unwrap();
        assert!(self.engine.state(&unit).await.is_err());
        assert!(accepted);
        assert!(!control.interrupt());
        if phase.is_some() {
            assert_eq!(run.outcome, Outcome::Interrupted);
            assert!(run.output.is_err());
            assert!(delay.is_some_and(|d| d < TIMING.confirm_within));
            assert_eq!(
                record.status(),
                State::Exited {
                    code: 137,
                    oom: false
                }
            );
            Vec::new()
        } else {
            assert_eq!(run.outcome, Outcome::Completed);
            run.output.unwrap()
        }
    }
}

fn work() -> Lease {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/gsm-hard-small.hearth.toml");
    let mut workload = load_manifest(path).unwrap().workload;
    workload.dataset_sha256 =
        "30102584560001a8e140d3e68ca2f96ceda11e6156b5298b8a349c5e2e0ff9c5".into();
    workload.dataset_items = 12;
    workload.params.insert("max_tokens".into(), 100.into());
    Lease {
        lease_id: "calibration".into(),
        job_id: "local".into(),
        shard_index: 0,
        items_start: 0,
        items_end: 1,
        runtime: VllmRuntime::reference(),
        workload,
        output_to_score: None,
        completions_to_score: vec![],
        max_output_bytes: hearth_client::api::MAX_OUTPUT_BYTES,
        quoted_ncu: 1.0,
        expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
    }
}

#[tokio::test]
#[ignore = "requires the fixed vLLM image, weights, local Docker and exclusive trial access"]
async fn a_fixed_container_finishes_and_loses_its_reservation_in_three_phases() {
    let lab = Lab::open();
    let bytes = lab.exercise(None, None, false).await;
    let texts: Vec<Completion> = parse_lines(&bytes).unwrap();
    assert_eq!(texts.len(), 4);
    let drained: Vec<Completion> = parse_lines(&lab.exercise(None, None, true).await).unwrap();
    assert_eq!(drained.len(), texts.len());
    for i in 0..3 {
        for phase in ["load", "generate", "score"] {
            let score = (phase == "score").then_some(texts.as_slice());
            assert!(lab.exercise(Some(phase), score, i == 2).await.is_empty());
        }
    }
}
