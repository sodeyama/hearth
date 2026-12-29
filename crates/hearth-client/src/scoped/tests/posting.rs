use super::vote::{auditor, ballot};
use super::*;

#[test]
fn require_full_evidence_for_the_writer_amount_and_only_count_agreeing_votes() {
    let l = rehearsal::Lab::new();
    let r = l.replay();
    let w = written::report(&r);
    let s = sample::sample(&r, &w);
    let a = r.received(&w, &task::output(), &[], &s).unwrap();
    let voters = [auditor(51), auditor(52), auditor(53)];
    let mut votes = vec![ballot(&a, 51, 0.0, 129000), ballot(&a, 52, 100.0, 130000)];
    assert!(a.posting(&votes, &voters, None, 139000).is_none());
    votes.push(ballot(&a, 53, 0.01, 131000));
    let post = a.posting(&votes, &voters, None, 139000).unwrap();
    assert_eq!(post.number, 1);
    assert_eq!(post.previous, "0".repeat(64));
    assert_eq!(post.writer_ncu, 1.25);
    assert_eq!(post.scores_ncu, &[1.25, 0.0, 1.25]);
    assert_eq!(post.total_ncu, 1.25);
    assert_eq!(post.cost(), Some(3.75));
    let line = post.clone().sign(&key(10)).unwrap();
    assert!(a.verifies_posting(&votes, &voters, None, &line));
    assert!(!a.verifies_posting(&votes, &voters, Some(&line), &line));
    assert!(!a.verifies_posting(&votes, &voters[..2], None, &line));
    assert!(a.posting(&votes, &voters, None, 131099).is_none());
    assert!(a.posting(&votes, &voters, None, 140001).is_none());
    for wrong in [
        Posting {
            total_ncu: post.total_ncu.next_up(),
            ..post.clone()
        },
        Posting {
            scores_ncu: vec![1.25, -0.0, 1.25],
            ..post.clone()
        },
        Posting {
            number: 2,
            ..post.clone()
        },
        Posting {
            previous: "21".repeat(32),
            ..post.clone()
        },
    ] {
        assert!(!a.verifies_posting(&votes, &voters, None, &wrong.sign(&key(10)).unwrap()));
    }
    let ack = Ack {
        posting: post.reference(),
        acknowledged: 139001,
    }
    .sign(&key(20))
    .unwrap();
    assert!(ack.acknowledges(&line, &post.home, &post.provider, 140000));
    assert!(!ack.acknowledges(&line, &post.provider, &post.home, 140000));
    assert!(!ack.acknowledges(&line, &post.home, &post.provider, 139000));
    votes[2] = ballot(&a, 53, 100.0, 131000);
    let denied = a.posting(&votes, &voters, None, 139000).unwrap();
    assert!(!denied.verified);
    assert_eq!(denied.writer_ncu, 0.0);
    assert_eq!(denied.scores_ncu, &[0.0, 1.25, 1.25]);
    assert_eq!(denied.cost(), Some(2.5));
    assert!(!a.verifies_posting(&votes, &voters, None, &line));
    let different = denied.sign(&key(10)).unwrap();
    assert!(!ack.acknowledges(&different, &post.home, &post.provider, 140000));
}
