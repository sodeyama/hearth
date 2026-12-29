use super::*;
use super::{fixture::two, journal::entries, witness::reopen};

#[test]
fn require_matching_machine_and_home_journals_before_simulating_import_or_acknowledgment() {
    let (a, b, c) = two();
    let (h, p) = (&a.broker, &b.broker);
    c.verified(&a, &b);
    let line = h.post_scoped_trial(&c.trial).unwrap();
    let mut over = line.body.clone();
    over.total_ncu += 1.25;
    let fake = over.sign(h.control_key.as_ref().unwrap()).unwrap();
    assert!(p.import_scoped_trial(h, &fake).is_err());
    assert!(h.import_scoped_trial(p, &line).is_err());
    assert_eq!((entries(h), entries(p)), (1, 0));
    let ack = p.import_scoped_trial(&reopen(h), &line).unwrap();
    assert_eq!(ack, reopen(p).import_scoped_trial(h, &line).unwrap());
    assert_eq!((entries(h), entries(p)), (1, 1));
    let mut other = ack.body.clone();
    other.posting = fake.body.reference();
    assert!(
        h.acknowledge_scoped_post(
            &c.trial,
            &other.sign(p.control_key.as_ref().unwrap()).unwrap()
        )
        .is_err()
    );
    assert!(h.acknowledge_scoped_post(&c.trial, &ack).unwrap());
    assert!(!reopen(h).acknowledge_scoped_post(&c.trial, &ack).unwrap());
    assert_eq!(h.post_scoped_trial(&c.trial).unwrap(), line);
    p.transact(|db| {
        assert_eq!(
            store::borrowed::credit(db, &a.owner.guild.domain)?,
            hearth_core::PeerCredit::default()
        );
        db.execute("UPDATE scoped_witnesses SET private_proof=x'7b7d'", [])?;
        Ok(())
    })
    .unwrap();
    assert!(p.import_scoped_trial(h, &line).is_err());
    assert_eq!((entries(h), entries(p)), (1, 1));
}

#[test]
fn even_a_genuine_line_waits_if_its_stored_evidence_is_damaged() {
    let (a, b, c) = two();
    let (h, p) = (&a.broker, &b.broker);
    c.verified(&a, &b);
    let line = h.post_scoped_trial(&c.trial).unwrap();
    h.transact(|db| {
        db.execute(
            "UPDATE scoped_opinions SET proof=x'7b7d' WHERE position=1",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(p.import_scoped_trial(h, &line).is_err());
    assert_eq!((entries(h), entries(p)), (1, 0));
}
