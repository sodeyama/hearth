use super::*;
use hearth_client::capacity::Agreement;

#[test]
fn either_direction_requires_an_active_local_record_before_signing() {
    for reverse in [false, true] {
        let (_a, first) = home("left.example");
        let (_b, second) = home("right.example");
        let (a, b) = if reverse {
            (&second, &first)
        } else {
            (&first, &second)
        };
        let right = b.invitation_home(&b.operator().unwrap());
        let left = a.invitation_home(&a.operator().unwrap());
        let doc = offer(a, 18, endpoint(&right.domain, right.key.clone()));
        let id = &doc.invitation.body.id;
        let reference = doc.invitation.body.reference();
        let sign = |issuer: &Broker, peer: &Guild, at: i64| {
            issuer.approve_capacity_at(id, peer, &reference, || at)
        };
        record(a, &doc, Propose, 100).unwrap();
        let one = record(a, &doc, Approve, 101).unwrap();
        assert!(sign(a, &right, 102).is_err());
        let two = record(b, &one, Approve, 103).unwrap();
        let active = record(a, &two, Exchange, 104).unwrap();
        assert!(sign(b, &left, 105).is_err());
        let other = record(b, &active, Exchange, 106).unwrap();
        assert!(a.approve_capacity_at(id, &right, "wrong", || 107).is_err());
        assert!(sign(b, &right, 107).is_err());
        let pair = Agreement {
            initiator: sign(a, &right, 108).unwrap(),
            recipient: sign(b, &left, 109).unwrap(),
        };
        assert!(pair.permits(&active, &left, &right, 109));
        assert!(pair.permits(&other, &right, &left, 109));
        assert!(a.peer(&right.domain).is_none() && b.peer(&left.domain).is_none());
        let close = record(b, &other, End, 110).unwrap();
        assert!(sign(b, &left, 111).is_err());
        record(a, &close, Exchange, 112).unwrap();
        assert!(sign(a, &right, 113).is_err());
        assert!(record(a, &active, Exchange, 114).is_err());
        assert!(sign(a, &right, 109).is_err());
    }
}
