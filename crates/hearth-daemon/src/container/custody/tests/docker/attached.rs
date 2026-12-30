use super::*;
use crate::custody::driver::Attachment;
use crate::watchdog::{Boundaries, Outcome, Reading, Timing};
use hearth_core::execution::{Limits, Observation, Permit, Sample, Window};
use std::num::NonZeroU64;

async fn attached(lab: &Lab, case: u8) -> io::Result<(Unit, Attachment)> {
    let name = format!("hearth-attach-{}", crate::random_id()?);
    let target = match case {
        4 | 6 | 7 => lab.prepare(&name, false).await?,
        5 => lab.fixture(&name, &["/usr/bin/grep", "-q", "one"]).await?,
        _ => lab.fixture(&name, &["/usr/bin/head", "-n", "1"]).await?,
    };
    let start = Instant::now();
    let mut clock = move || {
        let taken = Instant::now();
        let elapsed = taken.duration_since(start).as_millis() as u64;
        Some(Reading {
            sample: Sample {
                monotonic_ms: elapsed,
                unix_ms: 100_000 + elapsed as i64,
                error_ms: 0,
                wake_generation: 1,
            },
            taken,
            observation: Observation::Valid,
        })
    };
    let mut window = Window::new(
        Limits {
            valid_from_ms: 99_000,
            lease_end_ms: 140_000,
            consent_end_ms: 140_000,
            reservation_end_ms: Some(140_000),
            policy_end_ms: 140_000,
            shutdown_ms: NonZeroU64::new(9000).unwrap(),
        },
        Permit {
            sequence: 1,
            issued_ms: 99_000,
            expires_ms: 140_000,
        },
        clock().unwrap().sample,
    )
    .unwrap();
    let timing = Timing {
        interval: Duration::from_millis(10),
        confirm_within: Duration::from_secs(8),
    };
    let prepared = Boundaries::checked(&mut window, timing, &mut clock, None).unwrap();
    let bounds = Boundaries::checked(&mut window, timing, &mut clock, Some(prepared)).unwrap();
    let active = lab.engine.attach(&target, window, bounds, timing, clock)?;
    Ok((target, active))
}

#[tokio::test]
#[ignore = "requires an installed local CPU fixture image with head"]
async fn only_a_live_attachment_with_an_intact_bounded_reply_yields_output() -> io::Result<()> {
    let lab = Lab::new()?;
    for case in 0..7 {
        let (unit, mut active) = attached(&lab, case).await?;
        assert!(active.running().await);
        assert!(!active.input_open().await);
        let control = active.control();
        match case {
            1 => {
                assert!(control.finish());
                assert!(!active.authorize());
            }
            2 => {
                assert!(active.authorize());
                assert!(!active.authorize());
            }
            _ => assert!(active.authorize()),
        };
        assert_eq!(active.input_open().await, !matches!(case, 1 | 2));
        let limit = if case == 3 { 3 } else { 4 };
        let line = if case == 6 {
            vec![b'x'; 4 << 20]
        } else {
            b"one\n".to_vec()
        };
        let run = active.collect(line, limit);
        let decide = async {
            if case == 4 || case == 6 {
                sleep(Duration::from_millis(240)).await;
                assert!(control.interrupt());
            }
        };
        let (capture, ()) = tokio::join!(run, decide);
        let record = capture.exit.ok_or_else(unknown)?;
        assert!(record.matches(&unit));
        if case == 0 {
            assert_eq!(capture.outcome, Outcome::Completed);
            assert_eq!(capture.output?, b"one\n");
        } else {
            assert_ne!(capture.outcome, Outcome::Completed);
            assert!(capture.output.is_err());
        }
        assert!(!control.interrupt());
        lab.finish(&unit, record).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires a local Docker engine and the pinned CPU fixture image"]
async fn cancelling_the_caller_leaves_the_exact_unit_under_guard() -> io::Result<()> {
    let lab = Lab::new()?;
    let (unit, mut active) = attached(&lab, 7).await?;
    assert!(active.running().await);
    let witness = active.witness_for_test();
    drop(active);
    for _ in 0..160 {
        if let Some(exit) = witness.exit() {
            assert!(exit.matches(&unit));
            return lab.finish(&unit, exit.clone()).await;
        }
        sleep(Duration::from_millis(50)).await;
    }
    Err(unknown())
}

#[tokio::test]
#[ignore = "requires a local Docker engine and the pinned CPU fixture image"]
async fn losing_the_attach_client_during_an_idle_caller_still_interrupts() -> io::Result<()> {
    let lab = Lab::new()?;
    let (unit, mut active) = attached(&lab, 7).await?;
    assert!(active.running().await);
    let witness = active.witness_for_test();
    active
        .lose_client
        .store(true, std::sync::atomic::Ordering::Release);
    for _ in 0..160 {
        if let Some(exit) = witness.exit() {
            assert!(!active.authorize());
            let capture = active.collect(b"one\n".to_vec(), 4).await;
            assert!(capture.output.is_err());
            assert_eq!(capture.outcome, Outcome::Interrupted);
            return lab.finish(&unit, exit.clone()).await;
        }
        sleep(Duration::from_millis(50)).await;
    }
    Err(unknown())
}
