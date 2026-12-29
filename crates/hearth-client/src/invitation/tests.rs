use super::*;
use crate::introduction::decode;
use Side::*;
use hearth_core::SecretKey;

fn proposal() -> (Transcript, SecretKey, SecretKey) {
    let a = SecretKey::from_seed([7; 32]);
    let b = SecretKey::from_seed([8; 32]);
    let endpoint = |name: &str, key: &SecretKey| Endpoint {
        guild: Guild {
            domain: format!("{name}.example"),
            key: key.public_key(),
        },
        origin: format!("https://{name}.example/"),
    };
    let terms = Invitation {
        id: "a1".repeat(16),
        initiator: endpoint("home", &a),
        recipient: endpoint("away", &b),
        protocol: PROTOCOL.into(),
        issued: 10,
        expires: 100,
    };
    (
        Transcript {
            invitation: terms.sign(&a).unwrap(),
            approvals: vec![],
            acknowledgements: vec![],
            endings: vec![],
        },
        a,
        b,
    )
}

#[test]
fn terms_are_exact_and_one_copy_cannot_substitute_for_an_operator() {
    let (mut t, a, b) = proposal();
    assert!(!t.valid(9));
    assert!(t.valid(10));
    let reference = t.invitation.body.reference();
    let approve = |key: &SecretKey, side, approved| {
        Approval {
            invitation: reference.clone(),
            side,
            approved,
        }
        .sign(key)
        .unwrap()
    };
    for invalid in [
        approve(&a, Recipient, 20),
        approve(&b, Recipient, 100),
        approve(&b, Recipient, 9),
    ] {
        t.approvals = vec![invalid];
        assert!(!t.valid(110));
    }
    let left = approve(&a, Initiator, 20);
    t.approvals = vec![left.clone(), left.clone()];
    assert!(!t.valid(30));
    t.approvals = vec![left, approve(&b, Recipient, 25)];
    assert!(!t.valid(24));
    assert!(t.valid(25));
    assert!(t.acknowledgement(Initiator, 24).is_none());
    let ack = t.acknowledgement(Initiator, 25).unwrap();
    t.acknowledgements = vec![ack.clone().sign(&b).unwrap()];
    assert!(!t.valid(30));
    t.acknowledgements = vec![ack.sign(&a).unwrap()];
    assert!(t.valid(30));
    let right = t.acknowledgement(Recipient, 26).unwrap().sign(&b).unwrap();
    t.acknowledgements.push(right);
    assert!(t.valid(110));
    let mut copy = t.clone();
    copy.approvals[0] = approve(&a, Initiator, 21);
    assert!(!copy.valid(110));
    let terminate = End {
        invitation: reference,
        side: Recipient,
        reason: Reason::Withdraw,
        ended: 105,
    };
    t.endings.push(terminate.sign(&b).unwrap());
    assert!(t.valid(110));
    assert!(!t.valid(104));
    t.endings[0].body.reason = Reason::Decline;
    assert!(!t.valid(110));
}

#[test]
fn refuse_ambiguous_addresses_and_misbound_invitations() {
    let (t, a, b) = proposal();
    let mut doc = t.clone();
    for url in [
        "http://host.example/",
        "https://host.example/a",
        "https://user@host.example/",
        "https://host.example/?x",
        "https://host.example/#",
        "https://host.example/../",
        "https://home.example/",
        "https://host.example:443/",
    ] {
        let mut body = t.invitation.body.clone();
        body.recipient.origin = url.into();
        doc.invitation = body.sign(&a).unwrap();
        assert!(!doc.valid(11));
    }
    doc.invitation = t.invitation.body.clone().sign(&b).unwrap();
    assert!(!doc.valid(11));
    let mut changed = t.clone();
    changed.invitation.body.expires = 101;
    assert!(!changed.valid(11));
    let mut body = t.invitation.body.clone();
    body.protocol = "peer/1".into();
    doc.invitation = body.sign(&a).unwrap();
    assert!(!doc.valid(11));
    let encoded = serde_json::to_vec(&t).unwrap();
    assert_eq!(decode::<Transcript>(&encoded).unwrap(), t);
}

#[test]
fn encoded_bytes_and_termination_roles_are_bounded() {
    let (mut t, a, b) = proposal();
    let mut bytes = serde_json::to_vec(&t).unwrap();
    bytes.resize(crate::introduction::LIMIT, b' ');
    assert_eq!(decode::<Transcript>(&bytes).unwrap(), t);
    bytes.push(b' ');
    assert!(decode::<Transcript>(&bytes).is_err());
    for (side, key, reason) in [
        (Initiator, &a, Reason::Cancel),
        (Recipient, &b, Reason::Decline),
    ] {
        let mut end = End {
            invitation: t.invitation.body.reference(),
            side,
            reason,
            ended: 99,
        };
        t.endings = vec![end.clone().sign(key).unwrap()];
        assert!(t.valid(105));
        end.ended = 100;
        t.endings = vec![end.clone().sign(key).unwrap()];
        assert!(!t.valid(105));
        end.ended = 99;
        end.side = side.other();
        let other = if side == Initiator { &b } else { &a };
        t.endings = vec![end.sign(other).unwrap()];
        assert!(!t.valid(105));
    }
}
