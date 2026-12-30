use super::*;
use Operation::{Approve, End, Exchange, Propose};
use Side::*;

pub(crate) fn offer() -> (Transcript, SecretKey, SecretKey) {
    let a = SecretKey::from_seed([10; 32]);
    let b = SecretKey::from_seed([20; 32]);
    let endpoint = |domain: &str, key: &SecretKey| Endpoint {
        guild: Guild {
            domain: domain.to_owned(),
            key: key.public_key(),
        },
        origin: format!("https://{domain}/"),
    };
    let invite = Invitation {
        id: "12".repeat(16),
        initiator: endpoint("a.example", &a),
        recipient: endpoint("b.example", &b),
        protocol: PROTOCOL.into(),
        issued: 100,
        expires: 200,
    };
    let draft = Transcript {
        invitation: invite.sign(&a).unwrap(),
        approvals: vec![],
        acknowledgements: vec![],
        endings: vec![],
    };
    let pending = draft.transition(None, Initiator, &a, Propose, 101).unwrap();
    (pending, a, b)
}

#[test]
fn each_operator_must_approve_and_recover_the_same_ack() {
    let (pending, a, b) = offer();
    assert!(
        pending
            .transition(None, Recipient, &b, Exchange, 102)
            .is_err()
    );
    let left = pending
        .transition(Some(&pending), Initiator, &a, Approve, 103)
        .unwrap();
    assert_eq!(left.phase(103), Phase::Pending);
    assert!(left.acknowledge(Initiator, &a, 104).is_err());
    assert!(left.transition(None, Initiator, &a, Approve, 104).is_err());
    assert!(left.transition(None, Recipient, &a, Approve, 104).is_err());
    let right = left.transition(None, Recipient, &b, Approve, 105).unwrap();
    assert_eq!(right.phase(105), Phase::Agreed);
    let ack_b = right.acknowledge(Recipient, &b, 106).unwrap();
    assert_eq!(ack_b.phase(106), Phase::Agreed);
    assert_eq!(ack_b.acknowledge(Recipient, &b, 107).unwrap(), ack_b);
    let agreed = ack_b
        .transition(Some(&left), Initiator, &a, Exchange, 108)
        .unwrap();
    let active = agreed.acknowledge(Initiator, &a, 109).unwrap();
    assert_eq!(active.phase(109), Phase::Active);
    assert!(
        active
            .transition(Some(&ack_b), Recipient, &b, Exchange, 200)
            .is_err()
    );
    assert!(
        active
            .transition(None, Recipient, &b, Approve, 110)
            .is_err()
    );
    let other = active
        .transition(Some(&ack_b), Recipient, &b, Exchange, 110)
        .unwrap();
    assert_eq!(other.phase(200), Phase::Active);
    let ended = other
        .transition(Some(&other), Recipient, &b, End, 220)
        .unwrap();
    let closed = ended
        .transition(Some(&active), Initiator, &a, Exchange, 221)
        .unwrap();
    assert_eq!(closed.phase(221), Phase::Closed);
    assert!(
        active
            .transition(Some(&closed), Initiator, &a, Exchange, 222)
            .is_err()
    );
    assert_eq!(
        closed
            .transition(Some(&closed), Initiator, &a, Exchange, 222)
            .unwrap(),
        closed
    );
}

#[test]
fn a_late_approval_cannot_overrule_a_cancel_or_decline() {
    let (offer, a, b) = offer();
    let right = offer.transition(None, Recipient, &b, Approve, 105).unwrap();
    let cancelled = offer
        .transition(Some(&offer), Initiator, &a, End, 106)
        .unwrap();
    assert!(
        right
            .transition(Some(&cancelled), Initiator, &a, Exchange, 107)
            .is_err()
    );
    let closed = cancelled
        .transition(Some(&right), Recipient, &b, Exchange, 108)
        .unwrap();
    assert_ne!(closed, cancelled);
    assert_eq!(
        cancelled
            .transition(Some(&closed), Recipient, &b, Exchange, 109)
            .unwrap(),
        closed
    );
    assert_eq!(
        closed.ending(Initiator).unwrap().body.reason,
        Reason::Cancel
    );
    let decline = offer.transition(None, Recipient, &b, End, 109).unwrap();
    let closed = decline
        .transition(Some(&offer), Initiator, &a, Exchange, 110)
        .unwrap();
    assert_eq!(closed.phase(110), Phase::Closed);
    assert_eq!(offer.phase(200), Phase::Expired);
    assert!(offer.transition(None, Recipient, &b, Approve, 200).is_err());
}
