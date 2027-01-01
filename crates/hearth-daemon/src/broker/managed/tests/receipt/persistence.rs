use super::*;

mod draw;

fn writing(lab: &Lab, items: u32) -> (WritingProof, ShardOutput) {
    let b = &lab.broker;
    let (plan, policies) = pool(lab, 1, items);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&policies[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    valid(&plan, &policies[0], &r, &d)
}

fn fault(b: &Broker, trigger: &str) {
    b.transact(|db| {
        db.execute_batch(&format!("CREATE TEMP TRIGGER skip {trigger} END;"))?;
        Ok(())
    })
    .unwrap()
}

fn counts(b: &Broker, starts: u32, receipts: u32) {
    b.transact(|db| {
        let sql = "SELECT (SELECT count(*) FROM managed_starts),
            (SELECT count(*) FROM managed_receipts WHERE audit='waiting'),
            (SELECT count(*) FROM managed_slots WHERE state='accepted'),
            (SELECT count(*) FROM managed_attempts WHERE state='accepted'
             AND returned_ms IS NOT NULL AND release IS NOT NULL),
            (SELECT count(*) FROM managed_attempts WHERE state='held' AND returned_ms IS NULL),
            (SELECT count(*) FROM managed_slots WHERE state='held'),
            (SELECT count(*) FROM members WHERE ncu!=0)";
        let row: [u32; 7] = db.query_row(sql, [], |r| {
            Ok([
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ])
        })?;
        let held = 1 - receipts;
        assert_eq!(row, [starts, receipts, receipts, receipts, held, held, 0]);
        Ok(())
    })
    .unwrap()
}

fn restore(b: &Broker) {
    b.transact(|db| Ok(db.execute_batch("DROP TRIGGER skip")?))
        .unwrap();
}

#[test]
fn a_missing_standalone_start_is_not_acknowledged() {
    for trigger in [
        "BEFORE INSERT ON managed_starts BEGIN SELECT RAISE(IGNORE);",
        "AFTER INSERT ON managed_starts BEGIN DELETE FROM managed_starts;",
        "AFTER INSERT ON managed_starts BEGIN UPDATE managed_slots SET shard=shard+100;",
    ] {
        let lab = Lab::new();
        let b = &lab.broker;
        let start = writing(&lab, 16).0.start();
        fault(b, trigger);
        let missing = b.start_at(&start, || BASE + 250);
        counts(b, 0, 0);
        assert!(matches!(missing, Err(BrokerError::Storage(_))));
        restore(b);
        assert!(b.start_at(&start, || BASE + 251).unwrap());
        assert!(!b.start_at(&start, || BASE + 252).unwrap());
        counts(b, 1, 0);
    }
}

#[tokio::test]
async fn an_incomplete_acceptance_keeps_the_lease_until_the_same_submission_succeeds() {
    let mut incomplete = Vec::new();
    const SKIP: &str = "SELECT RAISE(IGNORE)";
    const ERASE_START: &str = "DELETE FROM managed_starts";
    const RECEIPT: &str = "AFTER INSERT ON managed_receipts";
    const SLOT: &str = "AFTER UPDATE OF state ON managed_slots";
    for (change, action, started) in [
        ("BEFORE INSERT ON managed_starts", SKIP, false),
        ("BEFORE INSERT ON managed_audit_windows", SKIP, false),
        (SLOT, "DELETE FROM managed_audit_windows", true),
        (SLOT, "UPDATE managed_audit_windows SET expired=1", false),
        ("BEFORE INSERT ON managed_receipts", SKIP, false),
        ("BEFORE INSERT ON managed_receipts", SKIP, true),
        ("BEFORE UPDATE OF state ON managed_attempts", SKIP, false),
        ("BEFORE UPDATE OF state ON managed_slots", SKIP, true),
        ("AFTER INSERT ON managed_starts", ERASE_START, false),
        (RECEIPT, "DELETE FROM managed_receipts", false),
        (RECEIPT, "UPDATE managed_receipts SET draw=x'00'", true),
        (SLOT, ERASE_START, true),
        (SLOT, "UPDATE managed_attempts SET release=x'00'", false),
        (SLOT, "UPDATE managed_slots SET shard=shard+100", true),
        (SLOT, "UPDATE managed_attempts SET assignment=x'00'", false),
    ] {
        let lab = Lab::new();
        let b = &lab.broker;
        let (proof, output) = writing(&lab, 16);
        if started {
            assert!(b.start_at(&proof.start(), || BASE + 250).unwrap());
        }
        fault(b, &format!("{change} BEGIN {action};"));
        if b.accept_at(&proof, &output, || BASE + 300).await.is_ok() {
            incomplete.push((change, action, started));
            continue;
        }
        counts(b, u32::from(started), 0);
        restore(b);
        let ack = b.accept_at(&proof, &output, || BASE + 301).await.unwrap();
        assert_eq!(ack.body.accepted, BASE + 301);
        let home = Broker::open(b.config.clone())
            .unwrap()
            .with_device_control()
            .unwrap();
        assert_eq!(home.accept_writing(&proof, &output).await.unwrap(), ack);
        assert!(!home.note_start(&proof.start()).unwrap());
        counts(&home, 1, 1);
    }
    assert!(incomplete.is_empty(), "{incomplete:?}");
}

#[tokio::test]
async fn replay_needs_the_original_start_return_and_accepted_slot() {
    let mut inconsistent = Vec::new();
    for change in [
        "UPDATE managed_starts SET recorded_ms=recorded_ms+1",
        "UPDATE managed_starts SET started_ms=started_ms+1",
        "UPDATE managed_attempts SET returned_ms=returned_ms+1",
        "UPDATE managed_attempts SET release=x'00'",
        "UPDATE managed_attempts SET state='surrendered'",
        "UPDATE managed_slots SET state='closed' WHERE state='accepted'",
        "UPDATE managed_slots SET attempt=attempt+1 WHERE state='accepted'",
    ] {
        let lab = Lab::new();
        let b = &lab.broker;
        let (proof, output) = writing(&lab, 16);
        let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
        assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
        b.transact(|db| {
            assert_eq!(db.execute(change, [])?, 1);
            Ok(())
        })
        .unwrap();
        if b.accept_writing(&proof, &output).await.is_ok() {
            inconsistent.push(change);
        }
    }
    assert!(inconsistent.is_empty(), "{inconsistent:?}");
}

#[tokio::test]
async fn a_receipt_from_before_separate_start_reports_still_replays() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output) = writing(&lab, 16);
    let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    b.transact(|db| {
        assert_eq!(db.execute("DELETE FROM managed_starts", [])?, 1);
        Ok(())
    })
    .unwrap();
    let home = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert_eq!(home.accept_writing(&proof, &output).await.unwrap(), ack);
    assert!(!home.note_start(&proof.start()).unwrap());
    counts(&home, 0, 1);
}

#[tokio::test]
async fn replay_checks_the_stored_draw_without_resampling_or_contacting_the_writer() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output) = writing(&lab, 16);
    let receipt = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    let read = || {
        b.transact(|db| {
            Ok(
                db.query_row("SELECT draw FROM managed_receipts", [], |row| {
                    row.get::<_, Vec<u8>>(0)
                })?,
            )
        })
        .unwrap()
    };
    let write = |sample: &[u8]| {
        b.transact(|db| {
            assert_eq!(
                db.execute("UPDATE managed_receipts SET draw=?1", [sample])?,
                1
            );
            Ok(())
        })
        .unwrap();
    };
    let original = read();
    assert_eq!(original, b"[0,1,2,3]");
    let oversized = format!("[0,1,2,3]{}", " ".repeat(2048));
    let mut invalid = Vec::new();
    for (case, sample) in [
        "\0",
        "[]",
        "[0,1,2]",
        "[0,1,1,3]",
        "[0,2,1,3]",
        "[0,1,2,4]",
        "[0,-1,2,3]",
        "[0,1,2,3.0]",
        oversized.as_str(),
    ]
    .into_iter()
    .enumerate()
    {
        write(sample.as_bytes());
        if b.accept_writing(&proof, &output).await.is_ok() {
            invalid.push(case);
        }
        assert_eq!(read(), sample.as_bytes());
        counts(b, 1, 1);
    }
    write(&original);
    assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), receipt);
    assert_eq!(read(), original);
    counts(b, 1, 1);
    assert!(
        invalid.is_empty(),
        "accepted invalid draw cases: {invalid:?}"
    );
}

#[tokio::test]
#[ignore = "manual receipt recovery timing with ten thousand other open shards"]
async fn measure_receipt_recovery_with_ten_thousand_open_shards() {
    let mut lab = Lab::new();
    lab.broker.config.policy.max_shards_per_job = 10_001;
    let b = &lab.broker;
    let (proof, output) = writing(&lab, 40_004);
    let open = || {
        b.transact(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM managed_slots WHERE state='open'",
                [],
                |r| r.get::<_, u32>(0),
            )?)
        })
        .unwrap()
    };
    assert_eq!(open(), 10_000);
    let begin = std::time::Instant::now();
    let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    let first = begin.elapsed();
    let begin = std::time::Instant::now();
    for _ in 0..10 {
        assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
    }
    eprintln!(
        "acceptance {first:?}, 10 exact receipt replays {:?}",
        begin.elapsed()
    );
    let due = audit_clock(b).2;
    let begin = std::time::Instant::now();
    for at in [due - 1, due, due + 1] {
        b.tick(instant(at)).unwrap();
    }
    eprintln!(
        "three housekeeping rounds across expiry {:?}",
        begin.elapsed()
    );
    assert!(audit_clock(b).3);
    assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
    counts(b, 1, 1);
    assert_eq!(open(), 10_000);
}

fn audit_clock(b: &Broker) -> (i64, u32, i64, bool) {
    b.transact(|db| {
        Ok(db.query_row(
            "SELECT accepted_ms, hours, deadline_ms, expired FROM managed_audit_windows",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?)
    })
    .unwrap()
}

#[tokio::test]
async fn private_audit_expiry_survives_restart_clock_rollback_and_exact_replay() {
    let mut lab = Lab::new();
    lab.broker.config.policy.audit_window_hours = 1;
    let b = &lab.broker;
    let (proof, output) = writing(&lab, 16);
    let at = BASE + 300;
    let due = at + 3_600_000;
    let ack = b.accept_at(&proof, &output, || at).await.unwrap();
    let mut cfg = b.config.clone();
    cfg.policy.audit_window_hours = 72;
    let home = Broker::open(cfg.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    home.tick(instant(due - 1)).unwrap();
    assert_eq!(audit_clock(&home), (at, 1, due, false));
    fault(
        &home,
        "BEFORE UPDATE ON managed_audit_windows BEGIN SELECT RAISE(IGNORE);",
    );
    assert!(matches!(
        home.tick(instant(due)),
        Err(BrokerError::Storage(_))
    ));
    assert_eq!(audit_clock(&home), (at, 1, due, false));
    restore(&home);
    home.tick(instant(due)).unwrap();
    assert_eq!(audit_clock(&home), (at, 1, due, true));
    drop(home);
    let home = Broker::open(cfg).unwrap().with_device_control().unwrap();
    for when in [due - 1, due, due + 1] {
        home.tick(instant(when)).unwrap();
        assert_eq!(home.accept_at(&proof, &output, || when).await.unwrap(), ack);
        assert_eq!(audit_clock(&home), (at, 1, due, true));
        counts(&home, 1, 1);
    }
    home.transact(|db| {
        for change in [
            "hours=2",
            "accepted_ms=accepted_ms-1",
            "expired=0",
            "draw_signature=NULL",
            "draw_signature=NULL,legacy_draw=x'5b305d'",
        ] {
            assert!(
                db.execute(&format!("UPDATE managed_audit_windows SET {change}"), [])
                    .is_err()
            );
        }
        db.execute_batch("DROP TRIGGER managed_retain_window")?;
        assert_eq!(db.execute("DELETE FROM managed_audit_windows", [])?, 1);
        assert!(
            db.execute(
                "INSERT INTO managed_audit_windows(slot,accepted_ms,hours,expired,draw_signature)
             SELECT slot,accepted_ms,1,0,?1 FROM managed_receipts",
                [&ack.signature]
            )
            .is_err()
        );
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        home.accept_writing(&proof, &output).await,
        Err(BrokerError::Storage(_))
    ));
}

#[tokio::test]
async fn a_private_audit_window_is_at_most_an_unsigned_32_bit_number_of_hours() {
    for hours in [0, u32::MAX] {
        let mut lab = Lab::new();
        lab.broker.config.policy.audit_window_hours = hours;
        let b = &lab.broker;
        let (proof, output) = writing(&lab, 16);
        let at = BASE + 300;
        let ack = b.accept_at(&proof, &output, || at).await.unwrap();
        let due = at + i64::from(hours) * 3_600_000;
        assert_eq!(audit_clock(b), (at, hours, due, hours == 0));
        assert_eq!(b.accept_at(&proof, &output, || due).await.unwrap(), ack);
        counts(b, 1, 1);
        b.transact(|db| {
            let bad =
                "INSERT INTO managed_audit_windows(slot,accepted_ms,hours,expired,draw_signature)
                       VALUES ('bad',?1,?2,0,?3)";
            for (start, window) in [(i64::MAX, 1), (1, 0), (1, -1), (1, i64::from(u32::MAX) + 1)] {
                assert!(
                    db.execute(bad, params![start, window, ack.signature])
                        .is_err()
                );
            }
            Ok(())
        })
        .unwrap();
    }
}

#[tokio::test]
async fn migrating_a_pre_window_receipt_never_refreshes_its_deadline() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output) = writing(&lab, 16);
    let at = BASE + 300;
    let ack = b.accept_at(&proof, &output, || at).await.unwrap();
    b.transact(|db| {
        db.execute_batch(
            "DROP TRIGGER managed_require_window;
                          DROP TABLE managed_audit_windows; PRAGMA user_version=47;",
        )?;
        Ok(())
    })
    .unwrap();
    let mut cfg = b.config.clone();
    cfg.policy.audit_window_hours = 72;
    let home = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let due = at + 24 * 3_600_000;
    assert_eq!(audit_clock(&home), (at, 24, due, false));
    b.transact(|db| {
        let old = "INSERT INTO managed_receipts
            SELECT 'old',lease,delivery,accepted_ms,proof,receipt,output,metrics,draw,audit
            FROM managed_receipts";
        let e = db.execute(old, []).unwrap_err();
        assert!(e.to_string().contains("missing managed audit window"));
        Ok(())
    })
    .unwrap();
    home.tick(instant(due)).unwrap();
    assert_eq!(audit_clock(&home), (at, 24, due, true));
    assert_eq!(home.accept_writing(&proof, &output).await.unwrap(), ack);
    counts(&home, 1, 1);
}

#[tokio::test]
async fn a_private_timeout_failure_does_not_undo_other_housekeeping() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, out) = writing(&lab, 16);
    b.accept_at(&proof, &out, || BASE + 300).await.unwrap();
    let due = audit_clock(b).2;
    let remember = || {
        b.transact(|db| Ok(store::insert_request(db, &hash(120), instant(BASE))?))
            .unwrap()
    };
    assert!(remember());
    assert!(!remember());
    fault(
        b,
        "BEFORE UPDATE ON managed_audit_windows BEGIN SELECT RAISE(IGNORE);",
    );
    assert!(b.tick(instant(due)).is_err());
    assert!(!audit_clock(b).3);
    assert!(remember(), "expired requests were not cleared");
    restore(b);
    fault(
        b,
        "AFTER UPDATE ON managed_audit_windows BEGIN DELETE FROM managed_audit_windows;",
    );
    assert!(b.tick(instant(due)).is_err());
    assert!(remember());
    assert!(!audit_clock(b).3);
    restore(b);
    b.tick(instant(due)).unwrap();
    assert!(audit_clock(b).3);
}

#[tokio::test]
async fn a_frozen_audit_window_cannot_be_deleted_or_replaced() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, out) = writing(&lab, 16);
    let ack = b.accept_at(&proof, &out, || BASE + 300).await.unwrap();
    let before = audit_clock(b);
    b.transact(|db| {
        let replace = "INSERT OR REPLACE INTO managed_audit_windows(slot,accepted_ms,hours,expired,draw_signature)
                     SELECT slot,accepted_ms,48,0,draw_signature FROM managed_audit_windows";
        assert!(db.execute(replace, []).is_err());
        assert!(db.execute("DELETE FROM managed_audit_windows", []).is_err());
        Ok(())
    })
    .unwrap();
    assert_eq!(audit_clock(b), before);
    assert_eq!(b.accept_writing(&proof, &out).await.unwrap(), ack);
}
