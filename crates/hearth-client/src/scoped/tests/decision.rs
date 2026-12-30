use super::vote::{auditor, ballot};
use super::*;
use Finding::*;

#[test]
fn two_independent_votes_or_a_later_deciding_vote_are_required() {
    let l = rehearsal::Lab::new();
    let r = l.replay();
    let w = written::report(&r);
    let s = sample::sample(&r, &w);
    let a = r.received(&w, &task::output(), &[], &s).unwrap();
    let eligible = [auditor(51), auditor(52), auditor(53)];
    let judge = |votes: &[Opinion]| a.judge(votes, &eligible).unwrap();
    let mut votes = vec![];
    assert_eq!(judge(&votes).finding, Pending);
    votes.push(ballot(&a, 51, 0.0, 129000));
    assert_eq!(judge(&votes).finding, Pending);
    votes.push(ballot(&a, 52, 0.04, 130000));
    assert_eq!(
        judge(&votes),
        Verdict {
            finding: Verified,
            agreeing: vec![0, 1],
            outvoted: vec![]
        }
    );
    assert!(a.judge(&votes, &eligible[..1]).is_none());
    votes.push(ballot(&a, 53, 0.0, 131000));
    assert!(a.judge(&votes, &eligible).is_none());
    votes.pop();
    votes[1] = ballot(&a, 51, 100.0, 130000);
    assert!(a.judge(&votes, &eligible).is_none());
    votes[1] = ballot(&a, 52, 100.0, 130000);
    assert_eq!(judge(&votes).finding, TieBreak);
    votes.push(ballot(&a, 53, 0.0, 130099));
    assert!(a.judge(&votes, &eligible).is_none());
    votes[2] = ballot(&a, 53, 5.0, 131000);
    assert_eq!(judge(&votes).finding, Unresolved);
    votes[2] = ballot(&a, 53, 0.0, 131000);
    assert_eq!(
        judge(&votes),
        Verdict {
            finding: Verified,
            agreeing: vec![0, 2],
            outvoted: vec![1]
        }
    );
    votes[2] = ballot(&a, 53, 100.0, 131000);
    assert_eq!(
        judge(&votes),
        Verdict {
            finding: Refuted,
            agreeing: vec![1, 2],
            outvoted: vec![0]
        }
    );
}
