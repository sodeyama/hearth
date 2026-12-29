use super::*;
use crate::managed::view::*;

fn job(slice: u32, n: u32) -> Page {
    Page {
        job: token(12),
        from: slice,
        targets: vec![offer(0).device.target],
        order_expires_ms: START + 400_000,
        counts: Totals {
            total: n,
            open: n,
            ..Totals::default()
        },
        rows: (slice..n)
            .take(PAGE as usize)
            .map(|shard| Row {
                shard,
                phase: Phase::Waiting,
                last: None,
            })
            .collect(),
    }
}
fn info() -> RunInfo {
    RunInfo {
        attempt: 1,
        device: offer(0).device.target,
        assigned_ms: START,
        permit_expires_ms: START + 60_000,
        start: None,
        stop_requested: false,
        returned: None,
    }
}

#[test]
fn observations_bind_the_member_job_and_exact_window_before_they_can_be_shown() {
    let a = owner();
    let data = |page| Observation {
        version: 1,
        owner: owner(),
        observed_at_ms: START + 1,
        data: Readout::Status { page },
    };
    let query = Inspect::Status {
        job: token(12),
        from: 0,
    };
    let page = job(0, 65);
    assert_eq!(page.next(), Some(64));
    assert_eq!(job(64, 65).next(), None);
    assert!(data(page.clone()).answers(&a, &query));
    let other = Account {
        key: key(7).public_key(),
        ..owner()
    };
    assert!(!data(page.clone()).answers(&other, &query));
    assert!(!data(page.clone()).answers(&a, &Inspect::Inventory));
    assert!(!data(job(1, 65)).answers(&a, &query));
    for i in 0..8 {
        let mut bad = page.clone();
        match i {
            0 => bad.rows[1].shard = 0,
            1 => bad.counts.exhausted = u32::MAX,
            2 => bad.targets.push(bad.targets[0].clone()),
            3 => bad.rows[0].phase = Phase::Assigned,
            4 => bad.job = token(13),
            5 => bad.rows.clear(),
            6 => bad.rows.push(bad.rows[0].clone()),
            _ => bad.counts.open = 7,
        }
        assert!(!data(bad).answers(&a, &query));
    }
}

#[test]
fn assignment_start_and_release_are_distinct_observations() {
    let mut page = job(0, 1);
    page.counts.open = 0;
    page.counts.held = 1;
    let good = |phase, last: RunInfo, now| {
        let mut p = page.clone();
        p.rows[0] = Row {
            shard: 0,
            phase,
            last: Some(last),
        };
        p.valid(now)
    };
    let at = START + 200;
    let mut r = info();
    assert!(good(Phase::Assigned, r.clone(), at));
    assert!(!good(Phase::StartReported, r.clone(), at));
    r.start = Some(StartTime {
        started_ms: START + 1,
        recorded_ms: START + 10,
    });
    assert!(!good(Phase::StartReported, r.clone(), START + 2));
    assert!(good(Phase::StartReported, r.clone(), at));
    assert!(!good(Phase::StartReported, r.clone(), r.permit_expires_ms));
    assert!(good(Phase::AwaitingReturn, r.clone(), r.permit_expires_ms));
    r.stop_requested = true;
    assert!(good(Phase::AwaitingReturn, r.clone(), at));
    r.stop_requested = false;
    page.counts.held = 0;
    page.counts.pending_audit = 1;
    r.returned = Some(ReturnTime {
        recorded_ms: at,
        ending: Ending::Finished,
    });
    page.rows[0] = Row {
        shard: 0,
        phase: Phase::PendingAudit,
        last: Some(r.clone()),
    };
    assert!(page.valid(at));
    let mut missing = page.clone();
    missing.rows[0].last.as_mut().unwrap().start = None;
    assert!(!missing.valid(at));
    r.returned.as_mut().unwrap().ending = Ending::NoStart;
    page.rows[0].last = Some(r);
    assert!(!page.valid(at));
}
