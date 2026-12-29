use super::*;

#[test]
fn one_read_cannot_be_replayed_for_another_account_page_or_single_job() {
    let alice = account("alice", 2, "a.example", 10);
    let bob = account("bob", 3, "a.example", 10);
    let cursor = "07".repeat(16);
    let q = Inspect {
        requester: alice.clone(),
        target: Lookup::List {
            after: cursor.clone(),
        },
        request: "02".repeat(16),
        issued: 5,
    };
    let mut ask = q.sign(&key(2)).unwrap();
    assert!(ask.asked(&alice, 5));
    assert!(!ask.asked(&alice, 60005));
    assert!(!ask.asked(&alice, 4));
    assert!(!ask.asked(&bob, 9));
    ask.body.target = Lookup::Show { job: cursor };
    assert!(!ask.asked(&alice, 7));
    assert!(ask.body.clone().sign(&key(2)).unwrap().asked(&alice, 7));
    ask.body.target = Lookup::Show { job: String::new() };
    assert!(!ask.body.sign(&key(2)).unwrap().asked(&alice, 7));
}

#[test]
fn either_operator_or_writer_may_refuse_with_no_co_signature() {
    let (_, r, _) = route::ticket(true);
    for n in [2, 3, 10, 20, 11] {
        let key = key(n);
        let end = Refusal {
            willingness: r.willing.body.reference(),
            signer: key.public_key(),
            issued: 117000,
        }
        .sign(&key)
        .unwrap();
        assert!(!end.ends(&r.willing, 116999));
        assert_eq!(end.ends(&r.willing, 117000), matches!(n, 3 | 10 | 20));
        let mut different = r.willing.clone();
        different.body.id = "91".repeat(16);
        assert!(!end.ends(&different, 117100));
    }
}
