use super::*;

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
    counts(b, 1, 1);
    assert_eq!(open(), 10_000);
}
