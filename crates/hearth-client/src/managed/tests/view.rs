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
        audit_deadline_ms: None,
    });
    page.rows[0] = Row {
        shard: 0,
        phase: Phase::PendingAudit,
        last: Some(r.clone()),
    };
    assert!(page.valid(at));
    let bytes = serde_json::to_string(&page).unwrap();
    assert!(!bytes.contains("audit_expired") && !bytes.contains("audit_deadline_ms"));
    assert_eq!(serde_json::from_str::<Page>(&bytes).unwrap(), page);
    let mut missing = page.clone();
    missing.rows[0].last.as_mut().unwrap().start = None;
    assert!(!missing.valid(at));
    r.returned.as_mut().unwrap().ending = Ending::NoStart;
    page.rows[0].last = Some(r);
    assert!(!page.valid(at));
}

#[test]
fn an_unverified_timeout_requires_a_finished_receipt_and_a_matching_deadline() {
    let mut page = job(0, 1);
    page.counts.open = 0;
    page.counts.audit_expired = 1;
    let accepted = START + 110;
    let end = accepted + 3_600_000;
    let mut run = info();
    run.start = Some(StartTime {
        started_ms: START + 1,
        recorded_ms: START + 2,
    });
    run.returned = Some(ReturnTime {
        recorded_ms: accepted,
        ending: Ending::Finished,
        audit_deadline_ms: Some(end),
    });
    page.rows[0] = Row {
        shard: 0,
        phase: Phase::AuditExpired,
        last: Some(run),
    };
    assert!(!page.valid(end - 1));
    assert!(page.valid(end) && page.valid(end + 1));
    let json = serde_json::to_string(&page).unwrap();
    assert_eq!(serde_json::from_str::<Page>(&json).unwrap(), page);
    for delta in [0, u32::MAX] {
        let at = accepted + i64::from(delta) * 3_600_000;
        let mut changed = page.clone();
        changed.rows[0]
            .last
            .as_mut()
            .unwrap()
            .returned
            .as_mut()
            .unwrap()
            .audit_deadline_ms = Some(at);
        assert!(changed.valid(at));
    }
    for n in 0..10 {
        let mut changed = page.clone();
        let row = &mut changed.rows[0];
        let last = row.last.as_mut().unwrap();
        let proof = last.returned.as_mut().unwrap();
        match n {
            0 => last.start = None,
            1 => last.permit_expires_ms = accepted,
            2 => proof.ending = Ending::Interrupted,
            3 => proof.audit_deadline_ms = None,
            4 => proof.audit_deadline_ms = Some(accepted - 3_600_000),
            5 => proof.audit_deadline_ms = Some(end - 1),
            6 => proof.audit_deadline_ms = Some(accepted + (i64::from(u32::MAX) + 1) * 3_600_000),
            7 => changed.counts.held = u32::MAX,
            8 => {
                changed.counts.audit_expired = 0;
                changed.counts.pending_audit = 1;
            }
            _ => {
                row.phase = Phase::PendingAudit;
                changed.counts.audit_expired = 0;
                changed.counts.pending_audit = 1;
            }
        }
        assert!(!changed.valid(i64::MAX));
    }
}

#[test]
fn a_stop_answer_cannot_change_the_scope_or_claim_an_impossible_count() {
    let request_id = token(36);
    let query = Inspect::Stop {
        request_id: request_id.clone(),
    };
    let values = Counts {
        total: 2,
        intake_closed: 2,
        execution_confirmed: 1,
        interruption_pending: 0,
        exit_unconfirmed: 1,
        idle: 0,
        handback_confirmed: 1,
    };
    let check = |counts: Counts, revision, request_id: String| {
        Observation {
            version: 1,
            owner: owner(),
            observed_at_ms: START,
            data: Readout::Stop {
                request_id,
                revision,
                counts,
            },
        }
        .answers(&owner(), &query)
    };
    assert!(check(values, 5, request_id.clone()));
    assert!(!check(values, 0, request_id.clone()));
    assert!(!check(values, 5, token(35)));
    for c in [
        Counts {
            intake_closed: 0,
            ..values
        },
        Counts { idle: 1, ..values },
        Counts {
            interruption_pending: 1,
            ..values
        },
        Counts {
            exit_unconfirmed: usize::MAX,
            ..values
        },
        Counts {
            handback_confirmed: usize::MAX,
            ..values
        },
        Counts {
            total: 65,
            exit_unconfirmed: 64,
            ..values
        },
        Counts {
            intake_closed: 1,
            interruption_pending: 1,
            exit_unconfirmed: 0,
            ..values
        },
    ] {
        assert!(!check(c, 5, request_id.clone()));
    }
}
