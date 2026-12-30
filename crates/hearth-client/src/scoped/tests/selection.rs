use super::*;
use crate::invitation::Transcript;

pub(super) fn selected() -> (Submission, Selection, Transcript) {
    let (job, route, doc) = route::ticket(true);
    let actor = &job.draft().review.requester;
    let s = submission();
    let text = s
        .manifest
        .replace(&key(4).public_key(), &key(20).public_key())
        .replace("away.example", "b.example")
        .replace("home.example", "a.example");
    let review = job.draft().review.reference();
    let alice = Credentials::new("github:alice", "a.example", key(2));
    let approval = ScopeApproval::approve(&text, &alice, &actor.guild.key, &review).unwrap();
    let stage = Stage {
        review,
        request: "12".repeat(16),
        issued: 98000,
    }
    .sign(&key(2))
    .unwrap();
    let file = Submission {
        manifest: text,
        approval,
        stage,
    };
    let bid = Bid {
        route: route.reference(),
        id: "13".repeat(16),
        issued: 120000,
        expires: 140000,
    }
    .sign(&key(20))
    .unwrap();
    let choice = Choice {
        stage: file.stage.body.reference(),
        bid: bid.body.reference(),
        job: job.id().into(),
        shard: 0,
        attempt: 1,
        lease: "14".repeat(16),
        issued: 121000,
        expires: 139000,
    }
    .sign(&key(10))
    .unwrap();
    (file, Selection { route, bid, choice }, doc.unwrap())
}

#[test]
fn both_operators_are_bound_to_the_same_offer_stage_and_finite_assignment() {
    let (file, s, doc) = selected();
    let writer = &s.route.willing.body.writer;
    let check = |f: &Submission, v: &Selection, at| {
        v.authentic(f, 98100, file.requester(), writer, Some(&doc), at)
    };
    assert!(check(&file, &s, 121000));
    assert!(!check(&file, &s, 120999));
    assert!(!check(&file, &s, 139000));
    let mut new_file = file.clone();
    new_file.stage.body.request = "ab".repeat(16);
    new_file.stage = new_file.stage.body.sign(&key(2)).unwrap();
    assert!(!check(&new_file, &s, 122000));
    let mut revised = s.clone();
    revised.bid.body.id = "91".repeat(16);
    revised.bid = revised.bid.body.sign(&key(20)).unwrap();
    assert!(!check(&file, &revised, 122000));
    for (shard, attempt, expires, issuer) in [
        (4, 1, 130000, 10),
        (1, 0, 130000, 10),
        (1, 1, 140001, 10),
        (1, 1, 130000, 20),
    ] {
        let mut wrong = s.clone();
        wrong.choice = Choice {
            shard,
            attempt,
            expires,
            ..s.choice.body.clone()
        }
        .sign(&key(issuer))
        .unwrap();
        assert!(!check(&file, &wrong, 122000));
    }
}
