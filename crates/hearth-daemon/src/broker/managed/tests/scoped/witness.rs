use super::fixture::{ProofCase, two};
use super::*;
use hearth_client::scoped::Testimony;

impl ProofCase {
    pub(super) fn observe(&self, h: &Broker, p: &Broker) -> Result<Testimony> {
        p.witness_scoped_trial(
            h,
            &self.rig.offer(&|| self.rig.local()),
            &self.trial,
            &self.capture,
            &self.out,
        )
    }
}

pub(super) fn reopen(p: &Broker) -> Broker {
    Broker::open(p.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap()
}

#[test]
fn a_provider_only_countersigns_after_checking_the_stored_choice_and_its_private_proof() {
    let (a, b, mut c) = two();
    let (h, p) = (&a.broker, &b.broker);
    let original = c.capture.clone();
    c.capture.proof.handback = c.capture.proof.handback.body.sign(&key(101)).unwrap();
    assert!(c.observe(h, p).is_err());
    c.capture = original.clone();
    c.capture.writer = c.capture.writer.body.sign(&key(101)).unwrap();
    assert!(c.observe(h, p).is_err());
    c.capture = original;
    c.out.bytes.push(0);
    assert!(c.observe(h, p).is_err());
    c.out.bytes.pop();
    let count = |b: &Broker| {
        b.transact(|db| {
            Ok(
                db.query_row("SELECT COUNT(*) FROM scoped_witnesses", [], |r| {
                    r.get::<_, u32>(0)
                })?,
            )
        })
        .unwrap()
    };
    assert_eq!(count(p), 0);
    let accepted = c.observe(h, p).unwrap();
    assert_eq!(c.observe(&reopen(h), &reopen(p)).unwrap(), accepted);
    assert_eq!((count(h), count(p)), (0, 1));
    let public = serde_json::to_string(&accepted).unwrap();
    let host = &c.rig.p.machine.body.host;
    for private in [
        &host.device.execution,
        &host.pool,
        &host.instance,
        &host.enforcer,
        &c.capture.grant.body.reservation,
    ] {
        assert!(!public.contains(private));
    }
    c.capture.proof.handback.body.unit = hash(50);
    c.capture.proof.handback = c.capture.proof.handback.body.sign(&key(121)).unwrap();
    assert!(c.observe(h, p).is_err());
    assert_eq!(count(p), 1);
}

#[test]
fn witness_replay_uses_historical_presence_but_still_requires_the_live_generation() {
    let (a, b, c) = two();
    let first = c.observe(&a.broker, &b.broker).unwrap();
    let now = Utc::now().timestamp_millis() + 1500;
    let seen = now - 10;
    assert!(seen > c.capture.grant.body.issued);
    let host = &c.rig.p.machine.body.host;
    b.broker
        .transact(|db| {
            db.execute(
                "UPDATE owner_devices SET last_seen_s=?1 WHERE id=?2",
                params![seen / 1000, host.device.target.id],
            )?;
            Ok(())
        })
        .unwrap();
    let h = reopen(&a.broker);
    let repeat = |p: &Broker, target: &Host, last, epoch, stop| {
        let local = || {
            let mut state = c.rig.local()?;
            state.host = target;
            state.last_seen_ms = last;
            state.epoch = epoch;
            state.stop_revision = stop;
            Some(state)
        };
        p.witness_trial_at(
            &h,
            &c.rig.offer(&local),
            &c.trial,
            &c.capture,
            &c.out,
            || now,
        )
    };
    let p = reopen(&b.broker);
    let epoch = c.rig.local().unwrap().epoch;
    assert_eq!(repeat(&p, host, seen, epoch, 0).unwrap(), first);
    assert!(repeat(&p, host, 1, epoch, 0).is_err());
    assert!(repeat(&p, host, seen, epoch + 1, 0).is_err());
    assert!(repeat(&p, host, seen, epoch, 1).is_err());
    let mut changed = host.clone();
    changed.device.target.generation += 1;
    assert!(repeat(&p, &changed, seen, epoch, 0).is_err());
    p.transact(|db| {
        db.execute(
            "UPDATE owner_devices SET revoked_s=?1 WHERE id=?2",
            params![now / 1000, host.device.target.id],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(repeat(&reopen(&p), host, seen, epoch, 0).is_err());
}
