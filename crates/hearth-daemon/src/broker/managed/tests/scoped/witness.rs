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
