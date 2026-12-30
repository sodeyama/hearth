use super::*;
use hearth_core::Score;

pub(super) fn auditor(n: u8) -> Account {
    account(&format!("audit{n}"), n, "a.example", 10)
}

pub(super) fn ballot(a: &Received<'_>, n: u8, level: f64, issued: i64) -> Opinion {
    let who = auditor(n);
    let slot = format!("{n:02x}").repeat(16);
    let rt = &a.replay().selection().route.willing.body.runtime;
    let (task, q) = a.question(&who, rt, &slot, issued, 136000).unwrap();
    let scores = vec![Score::from([level, 0.0]); a.draw().places().len()];
    let ordered: Vec<_> = task
        .sample
        .iter()
        .copied()
        .zip(scores.iter().copied())
        .collect();
    let result = task.result(&[], &[], &ordered).unwrap().digest().into();
    let vote = Vote {
        question: q.reference(),
        result,
        issued: issued + 100,
    }
    .sign(&key(n))
    .unwrap();
    Opinion {
        task,
        question: q.clone().sign(&key(10)).unwrap(),
        consent: q.sign(&key(n)).unwrap(),
        scores,
        vote,
    }
}

#[test]
fn a_score_requires_its_own_two_sided_approval_and_the_exact_signed_values() {
    let l = rehearsal::Lab::new();
    let r = l.replay();
    let o = task::output();
    let w = written::report(&r);
    let s = sample::sample(&r, &w);
    let a = r.received(&w, &o, &[], &s).unwrap();
    let opinion = ballot(&a, 51, 0.0, 129000);
    let valid = |v: &Opinion| a.checked_vote(v, &auditor(51));
    assert!(valid(&opinion));
    assert!(!a.checked_vote(&opinion, &auditor(52)));
    for who in [
        r.job().draft().review.requester.clone(),
        r.selection().route.willing.body.writer.clone(),
        account("other", 51, "b.example", 20),
        account("other", 3, "a.example", 10),
        account("alice", 54, "a.example", 10),
        account("other", 20, "a.example", 10),
    ] {
        assert!(
            a.question(
                &who,
                &opinion.task.runtime,
                &opinion.task.slot,
                129000,
                135000
            )
            .is_none()
        );
    }
    let mut wrong = opinion.clone();
    wrong.consent = wrong.question.clone();
    assert!(!valid(&wrong));
    let mut wrong = opinion.clone();
    wrong.scores[1].foreign = 0.01;
    assert!(!valid(&wrong));
    let mut wrong = opinion.clone();
    wrong.task.slot = "98".repeat(16);
    assert!(!valid(&wrong));
    let mut late = opinion.clone();
    late.vote.body.issued = 136000;
    late.vote = late.vote.body.sign(&key(51)).unwrap();
    assert!(!valid(&late));
    let mut stale = opinion;
    stale.vote = stale.vote.body.sign(&key(52)).unwrap();
    assert!(!valid(&stale));
}
