use super::*;
use hearth_client::managed::view::Inspect;

fn reads(lab: &Lab, job: &str, proof: &WritingProof) -> [bool; 3] {
    let b = &lab.broker;
    let page = |from| {
        let query = Inspect::Status {
            job: job.into(),
            from,
        };
        b.transact(|db| b.observe_managed(db, &lab.owner, &query, BASE + 400))
            .is_ok()
    };
    [b.note_start(&proof.start()).is_ok(), page(0), page(64)]
}

fn wide(lab: &Lab) -> (WritingProof, ShardOutput, String) {
    let runtime = OrderRuntime::Single(crate::MlxRuntime::reference());
    let (plan, p) = queue::sized_writers(lab, 1, 65 * 129, runtime, 129);
    let b = &lab.broker;
    b.transact(|db| {
        db.execute("UPDATE owner_devices SET last_seen_s=?1", [BASE / 1000])?;
        Ok(())
    })
    .unwrap();
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, output) = valid(&plan, &p[0], &r, &d);
    (proof, output, plan.order.body.job)
}

fn draw(b: &Broker) -> Vec<u8> {
    b.transact(|db| Ok(db.query_row("SELECT draw FROM managed_receipts", [], |r| r.get(0))?))
        .unwrap()
}

fn change(b: &Broker, sample: &[u8]) {
    b.transact(|db| {
        assert_eq!(
            db.execute("UPDATE managed_receipts SET draw=?1", [sample])?,
            1
        );
        Ok(())
    })
    .unwrap();
}

fn another(bytes: &[u8], output: &ShardOutput) -> Vec<u8> {
    let original: Vec<u32> = serde_json::from_slice(bytes).unwrap();
    assert_eq!(original.len(), 128);
    let offset = u32::from(original == (0..128).collect::<Vec<_>>());
    let other: Vec<u32> = (offset..offset + 128).collect();
    assert_ne!(original, other);
    for places in [original, other.clone()] {
        assert!(output.allows_audit_sample(64, &places));
    }
    serde_json::to_vec(&other).unwrap()
}

#[tokio::test]
async fn another_possible_sample_cannot_replace_the_original_draw_on_replay() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output, _) = wide(&lab);
    let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    let original = draw(b);
    let changed = another(&original, &output);
    change(b, &changed);
    let home = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let replay = home.accept_writing(&proof, &output).await;
    assert_eq!(draw(&home), changed);
    change(&home, &original);
    assert_eq!(home.accept_writing(&proof, &output).await.unwrap(), ack);
    counts(&home, 1, 1);
    assert!(replay.is_err());
}

#[tokio::test]
async fn a_different_draw_invalidates_both_pages_and_the_recovered_start() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output, job) = wide(&lab);
    let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    let original = draw(b);
    assert_eq!(reads(&lab, &job, &proof), [true; 3]);
    change(b, &another(&original, &output));
    let changed = reads(&lab, &job, &proof);
    change(b, &original);
    assert_eq!(reads(&lab, &job, &proof), [true; 3]);
    assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
    counts(b, 1, 1);
    assert_eq!(changed, [false; 3]);
}

#[tokio::test]
async fn recovering_a_legacy_start_from_the_receipt_alone_checks_the_original_copy() {
    let mut lab = Lab::new();
    let (proof, output, job) = wide(&lab);
    let b = &lab.broker;
    let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    let original = draw(b);
    as_version_48(b);
    b.transact(|db| {
        assert_eq!(db.execute("DELETE FROM managed_starts", [])?, 1);
        Ok(())
    })
    .unwrap();
    lab.broker = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let b = &lab.broker;
    assert_eq!(reads(&lab, &job, &proof), [true; 3]);
    counts(b, 0, 1);
    change(b, &another(&original, &output));
    assert_eq!(reads(&lab, &job, &proof), [false; 3]);
    assert!(b.accept_writing(&proof, &output).await.is_err());
    counts(b, 0, 1);
    change(b, &original);
    assert!(!b.note_start(&proof.start()).unwrap());
    assert_eq!(reads(&lab, &job, &proof), [true; 3]);
    assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
    counts(b, 0, 1);
}

#[tokio::test]
async fn a_malformed_legacy_copy_cannot_count_toward_the_owner_totals() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output, job) = wide(&lab);
    let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    let original = draw(b);
    let too_many = serde_json::to_vec(&(0..129).collect::<Vec<u32>>()).unwrap();
    for sample in [
        b"[]".as_slice(),
        b"[0,0]",
        b"[2,1]",
        b"[0, 1]",
        b"[4294967296]",
        b"?",
        &too_many,
    ] {
        as_version_48(b);
        change(b, sample);
        let _migrated = Broker::open(b.config.clone()).unwrap();
        assert_eq!(reads(&lab, &job, &proof), [false; 3], "{sample:?}");
        assert!(b.accept_writing(&proof, &output).await.is_err());
    }
    as_version_48(b);
    change(b, &original);
    let _migrated = Broker::open(b.config.clone()).unwrap();
    assert_eq!(reads(&lab, &job, &proof), [true; 3]);
    assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
    counts(b, 1, 1);
}

fn as_version_48(b: &Broker) {
    b.transact(|db| {
        db.execute_batch(
            "DROP TRIGGER managed_freeze_draw;
             DROP TRIGGER managed_require_draw;
             ALTER TABLE managed_audit_windows DROP COLUMN legacy_draw;
             ALTER TABLE managed_audit_windows DROP COLUMN draw_signature;
             PRAGMA user_version=48;",
        )?;
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn an_upgrade_freezes_the_previous_choice_without_claiming_a_signature() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output, _) = wide(&lab);
    let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    let original = draw(b);
    let changed = another(&original, &output);
    as_version_48(b);
    let home = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    home.transact(|db| {
        let saved: (Option<String>, Vec<u8>) = db.query_row(
            "SELECT draw_signature,legacy_draw FROM managed_audit_windows",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(saved, (None, original.clone()));
        assert!(
            db.execute(
                "UPDATE managed_audit_windows SET legacy_draw=?1",
                [&changed]
            )
            .is_err()
        );
        Ok(())
    })
    .unwrap();
    let old = "INSERT INTO managed_audit_windows(slot,accepted_ms,hours,expired)
        VALUES ('old',1,24,0)";
    b.transact(|db| {
        assert!(
            db.execute(old, [])
                .unwrap_err()
                .to_string()
                .contains("missing managed audit draw signature")
        );
        Ok(())
    })
    .unwrap();
    assert_eq!(home.accept_writing(&proof, &output).await.unwrap(), ack);
    change(&home, &changed);
    assert!(home.accept_writing(&proof, &output).await.is_err());
    change(&home, &original);
    assert_eq!(home.accept_writing(&proof, &output).await.unwrap(), ack);
    counts(&home, 1, 1);
}

#[tokio::test]
async fn a_damaged_or_missing_signature_never_turns_into_a_legacy_record() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output) = writing(&lab, 16);
    b.transact(|db| {
        db.execute_batch("DROP TRIGGER managed_freeze_draw")?;
        Ok(())
    })
    .unwrap();
    fault(
        b,
        "AFTER INSERT ON managed_receipts BEGIN UPDATE managed_audit_windows SET draw_signature=NULL;",
    );
    assert!(b.accept_at(&proof, &output, || BASE + 300).await.is_err());
    counts(b, 0, 0);
    restore(b);
    let ack = b.accept_at(&proof, &output, || BASE + 301).await.unwrap();
    let (signature, slot): (String, String) = b
        .transact(|db| {
            Ok(db.query_row(
                "SELECT draw_signature,slot FROM managed_audit_windows WHERE legacy_draw IS NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap();
    let payload = hearth_core::SigningPayload::new("hearth/managed/audit-draw/v1")
        .field(&slot)
        .field(ack.body.reference())
        .field(24u32.to_be_bytes())
        .field(draw(b));
    hearth_core::verify_signature(&lab.owner.guild.key, &payload, &signature).unwrap();
    let write = |value: Option<&str>| {
        b.transact(|db| {
            assert_eq!(
                db.execute(
                    "UPDATE managed_audit_windows SET draw_signature=?1",
                    [value]
                )?,
                1
            );
            Ok(())
        })
        .unwrap()
    };
    for bad in [None, Some(ack.signature.as_str())] {
        write(bad);
        assert!(b.accept_writing(&proof, &output).await.is_err());
    }
    write(Some(&signature));
    assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
    counts(b, 1, 1);
}

#[tokio::test]
async fn an_old_matching_copy_still_needs_a_possible_draw_for_the_output() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (proof, output) = writing(&lab, 16);
    let ack = b.accept_at(&proof, &output, || BASE + 300).await.unwrap();
    let original = draw(b);
    let oversized = vec![b'0'; 1410];
    for invalid in [
        b"[0,1,2]".as_slice(),
        b"[0,1,2,4]",
        b"[0, 1,2,3]",
        &oversized,
    ] {
        as_version_48(b);
        change(b, invalid);
        let home = Broker::open(b.config.clone())
            .unwrap()
            .with_device_control()
            .unwrap();
        let copied: Option<Vec<u8>> = home
            .transact(|db| {
                Ok(
                    db.query_row("SELECT legacy_draw FROM managed_audit_windows", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(
            copied.as_deref(),
            (invalid.len() <= 1409).then_some(invalid)
        );
        assert!(home.accept_writing(&proof, &output).await.is_err());
    }
    as_version_48(b);
    change(b, &original);
    let home = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert_eq!(home.accept_writing(&proof, &output).await.unwrap(), ack);
}
