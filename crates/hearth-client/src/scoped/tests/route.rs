use super::*;
use crate::invitation::{Operation::*, Side::*, Transcript};

fn active() -> Transcript {
    let (a, left, right) = crate::invitation::agreement_fixture();
    let l = a
        .transition(Some(&a), Initiator, &left, Approve, 102)
        .unwrap();
    let r = l
        .transition(None, Recipient, &right, Approve, 104)
        .unwrap()
        .acknowledge(Recipient, &right, 105)
        .unwrap();
    r.transition(Some(&l), Initiator, &left, Exchange, 106)
        .unwrap()
        .acknowledge(Initiator, &left, 107)
        .unwrap()
}

pub(super) fn ticket(peer: bool) -> (ScopedJob, Route, Option<Transcript>) {
    let doc = peer.then(active);
    let alice = account("alice", 2, "a.example", 10);
    let bob = if peer {
        account("bob", 3, "b.example", 20)
    } else {
        account("bob", 3, "a.example", 10)
    };
    let request = submission();
    let text = request
        .manifest
        .replace(&key(4).public_key(), &bob.guild.key)
        .replace("away.example", &bob.guild.domain)
        .replace("home.example", "a.example");
    let draft = ScopeDraft::preview(&text, &alice).unwrap();
    let reference = draft.review.reference();
    let k = Credentials::new("github:alice", "a.example", key(2));
    let approval = ScopeApproval::approve(&text, &k, &alice.guild.key, &reference).unwrap();
    let job = approval.verify(&text, &alice).unwrap();
    let tag = relationship(&alice.guild, &bob.guild, doc.as_ref(), 108000).unwrap();
    let willing = Willing {
        review: reference,
        requester: alice.clone(),
        writer: bob.clone(),
        runtime: draft.workload.runtimes[0].clone(),
        relationship: tag,
        id: "03".repeat(16),
        issued: 108000,
        expires: 173000,
    }
    .sign(&key(3))
    .unwrap();
    let decide = |issuer, n, expires| {
        Decision {
            willingness: willing.body.reference(),
            issuer,
            ceiling_ncu: 1.25,
            issued: 110000,
            expires,
        }
        .sign(&key(n))
        .unwrap()
    };
    let home = decide(alice.guild, 10, 171000);
    let partner = peer.then(|| decide(bob.guild, 20, 166000));
    (
        job,
        Route {
            willing,
            home,
            partner,
        },
        doc,
    )
}

#[test]
fn author_and_both_operators_have_independent_decisions_for_each_exact_writer() {
    for foreign in [false, true] {
        let (job, r, doc) = ticket(foreign);
        let who = &r.willing.body.writer;
        let allowed = |route: &Route| route.permits(&job, who, doc.as_ref(), 120000);
        assert!(allowed(&r));
        assert!(!r.permits(&job, who, doc.as_ref(), 109999));
        assert!(!r.permits(&job, who, doc.as_ref(), r.expires()));
        assert!(r.permits(&job, who, doc.as_ref(), r.expires() - 1));
        assert!(!r.permits(&job, &job.draft().review.requester, doc.as_ref(), 120000));
        let mut wrong = r.clone();
        wrong.willing = wrong.willing.body.sign(&key(2)).unwrap();
        assert!(!allowed(&wrong));
        let mut narrow = r.clone();
        narrow.home.body.ceiling_ncu = 1.0;
        narrow.home = narrow.home.body.sign(&key(10)).unwrap();
        assert_ne!(r.reference(), narrow.reference());
        assert!(!allowed(&narrow));
        let mut partner = r.clone();
        partner.partner = if foreign { None } else { Some(r.home.clone()) };
        assert!(!allowed(&partner));
        if let Some(doc) = doc.as_ref() {
            assert!(!r.permits(&job, who, None, 120000));
            let closed = doc
                .transition(Some(doc), Initiator, &key(10), End, 119)
                .unwrap();
            assert!(!r.permits(&job, who, Some(&closed), 120000));
            let mut wrong = r.clone();
            let mut limit = wrong.partner.take().unwrap().body;
            limit.ceiling_ncu = f64::NAN;
            wrong.partner = Some(limit.sign(&key(20)).unwrap());
            assert!(!allowed(&wrong));
            let mut wrong = r.clone();
            wrong.partner = Some(r.home.clone());
            assert!(!allowed(&wrong));
        }
    }
}
