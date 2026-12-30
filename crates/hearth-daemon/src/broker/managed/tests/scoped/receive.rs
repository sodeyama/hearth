use super::*;
use super::{
    fixture::{ProofCase, two},
    witness::reopen,
};
use hearth_client::scoped::{Sample, Testimony};

impl ProofCase {
    pub(super) fn accept(&self, h: &Broker, p: &Broker, w: &Testimony) -> Result<Signed<Sample>> {
        p.accept_scoped_trial(
            h,
            &self.rig.offer(&|| self.rig.local()),
            &self.trial,
            w,
            &self.out,
        )
    }
}

#[test]
fn a_home_draw_requires_a_provider_record_and_survives_lost_replies_without_new_randomness() {
    let (a, b, mut c) = two();
    let (h, p) = (&a.broker, &b.broker);
    let proposed = Testimony {
        writer: c.capture.writer.clone(),
        operator: c
            .capture
            .writer
            .body
            .clone()
            .sign(p.control_key.as_ref().unwrap())
            .unwrap(),
    };
    assert!(c.accept(h, p, &proposed).is_err());
    let w = c.observe(h, p).unwrap();
    assert_eq!(w, proposed);
    c.out.bytes.push(0);
    assert!(c.accept(h, p, &w).is_err());
    c.out.bytes.pop();
    let change = |cmd: &str| {
        h.transact(|db| {
            db.execute_batch(cmd)?;
            Ok(())
        })
        .unwrap()
    };
    change(
        "CREATE TRIGGER abort_sample AFTER INSERT ON scoped_samples BEGIN
            SELECT RAISE(ABORT, 'no space'); END;",
    );
    assert!(c.accept(h, p, &w).is_err());
    let counts = |b: &Broker| {
        b.transact(|db| {
            Ok(db.query_row(
        "SELECT (SELECT COUNT(*) FROM scoped_samples),(SELECT COUNT(*) FROM scoped_opinions)",
        [],|r|Ok((r.get::<_,u32>(0)?,r.get::<_,u32>(1)?)))?)
        })
        .unwrap()
    };
    assert_eq!(counts(h), (0, 0));
    change("DROP TRIGGER abort_sample;");
    let first = c.accept(h, p, &w).unwrap();
    let restored = Broker::with_dice(h.config.clone(), || panic!("duplicate draw"))
        .unwrap()
        .with_device_control()
        .unwrap();
    assert_eq!(first, c.accept(&restored, &reopen(p), &w).unwrap());
    assert_eq!(first.body.places, &[0, 1, 2, 3]);
    assert!(first.authentic(&a.owner.guild.key));
    assert_eq!(counts(&restored), (1, 0));
    assert_eq!(counts(p), (0, 0));
    c.out.metrics.insert("extra".into(), 1.0);
    assert!(c.accept(&restored, p, &w).is_err());
    c.out.metrics.clear();
    change("UPDATE scoped_samples SET output=x'0a';");
    assert!(c.accept(&restored, p, &w).is_err());
    assert_eq!(counts(h), (1, 0));
}

#[test]
fn a_damaged_private_witness_cannot_draw_a_sample_or_advance_an_existing_panel() {
    for column in ["private_proof", "prior_window"] {
        let (a, b, c) = two();
        let (h, p) = (&a.broker, &b.broker);
        let testimony = c.observe(h, p).unwrap();
        let set = |data: &[u8]| {
            p.transact(|db| {
                let old =
                    db.query_row(&format!("SELECT {column} FROM scoped_witnesses"), [], |r| {
                        r.get::<_, Vec<u8>>(0)
                    })?;
                assert_eq!(
                    db.execute(&format!("UPDATE scoped_witnesses SET {column}=?1"), [data])?,
                    1
                );
                Ok(old)
            })
            .unwrap()
        };
        let original = set(b"{}");
        let no_draw = Broker::with_dice(h.config.clone(), || {
            panic!("used randomness before validation")
        })
        .unwrap()
        .with_device_control()
        .unwrap();
        assert!(c.accept(&no_draw, &reopen(p), &testimony).is_err());
        let samples = || {
            h.transact(|db| {
                Ok(
                    db.query_row("SELECT COUNT(*) FROM scoped_samples", [], |r| {
                        r.get::<_, u32>(0)
                    })?,
                )
            })
            .unwrap()
        };
        assert_eq!(samples(), 0);
        set(&original);
        let first = c.accept(h, p, &testimony).unwrap();
        let voter = super::panel::voter(&a, 61);
        let mut changed = original.clone();
        changed.push(b' ');
        set(&changed);
        assert!(c.accept(&no_draw, &reopen(p), &testimony).is_err());
        assert!(c.ask(h, p, &voter).is_err());
        set(&original);
        let opinion = c.ballot(&a, &b, 61, 0.3);
        let consent = opinion.question.body.clone().sign(&key(61)).unwrap();
        set(b"{}");
        assert!(c.input(h, p, &voter, &consent).is_err());
        assert!(c.count(h, p, &opinion).is_err());
        set(&original);
        assert_eq!(first, c.accept(&no_draw, &reopen(p), &testimony).unwrap());
        assert!(c.count(h, p, &opinion).unwrap());
        assert_eq!(samples(), 1);
    }
}
