use super::*;
mod view;
use crate::invitation::{Operation::*, Side::*};
use hearth_core::SecretKey;

fn pair() -> (Transcript, SecretKey, SecretKey) {
    let (pending, a, b) = crate::invitation::agreement_fixture();
    let approved = pending
        .transition(Some(&pending), Initiator, &a, Approve, 102)
        .unwrap();
    let other = approved
        .transition(None, Recipient, &b, Approve, 104)
        .unwrap()
        .acknowledge(Recipient, &b, 105)
        .unwrap();
    let active = other
        .transition(Some(&approved), Initiator, &a, Exchange, 106)
        .unwrap()
        .acknowledge(Initiator, &a, 107)
        .unwrap();
    (active, a, b)
}

#[test]
fn both_operators_pin_both_acknowledgements_and_do_not_extend_the_introduction() {
    let (doc, a, b) = pair();
    let l = &doc.invitation.body.initiator.guild;
    let r = &doc.invitation.body.recipient.guild;
    let proposal = |who, at, end| Access::proposal(&doc, who, at, end);
    assert!(proposal(l, 106, 140).is_none());
    assert!(proposal(l, 108, 1009).is_none());
    let left = proposal(l, 108, 1008).unwrap();
    let right = proposal(r, 110, 500).unwrap();
    let grant = Agreement {
        initiator: left.clone().sign(&a).unwrap(),
        recipient: right.clone().sign(&b).unwrap(),
    };
    assert_eq!(grant.expires_ms(), Some(500000));
    for now in [110, 150, 499] {
        assert!(grant.permits(&doc, l, r, now));
        assert!(grant.permits(&doc, r, l, now));
    }
    for now in [109, 500, 1009] {
        assert!(!grant.permits(&doc, l, r, now));
    }
    assert!(!grant.permits(&doc, l, l, 112));
    let mut different = r.clone();
    different.domain = "c.example".into();
    assert!(!grant.permits(&doc, l, &different, 112));
    let closed = doc.transition(Some(&doc), Initiator, &a, End, 111).unwrap();
    assert!(!grant.permits(&closed, r, l, 112));
    assert!(Access::proposal(&closed, l, 112, 200).is_none());
    let mut incomplete = doc.clone();
    incomplete.acknowledgements.pop();
    assert!(!grant.permits(&incomplete, l, r, 112));
    assert!(Access::proposal(&incomplete, l, 113, 210).is_none());

    for side in [Initiator, Recipient] {
        let mut altered = doc.clone();
        let key = if side == Initiator { &a } else { &b };
        let ack = altered
            .acknowledgements
            .iter_mut()
            .find(|ack| ack.body.side == side)
            .unwrap();
        ack.body.acknowledged += 1;
        *ack = ack.body.clone().sign(key).unwrap();
        assert!(altered.valid(112));
        assert!(!grant.permits(&altered, l, r, 112));
    }
    for invalid in [
        Access {
            protocol: "introduction/1".into(),
            ..right.clone()
        }
        .sign(&b)
        .unwrap(),
        left.sign(&a).unwrap(),
        right.clone().sign(&a).unwrap(),
        Access {
            invitation: "0".repeat(64),
            ..right.clone()
        }
        .sign(&b)
        .unwrap(),
        Access {
            expires: 1011,
            ..right.clone()
        }
        .sign(&b)
        .unwrap(),
    ] {
        let mut bad = grant.clone();
        bad.recipient = invalid;
        assert!(!bad.permits(&doc, l, r, 112));
    }
    let mut renewed = grant.clone();
    renewed.recipient = proposal(r, 111, 500).unwrap().sign(&b).unwrap();
    assert!(renewed.permits(&doc, r, l, 112));
    assert_ne!(grant.reference(), renewed.reference());
}
