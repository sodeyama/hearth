use super::*;
use super::{fixture::two, witness::reopen};

pub(super) fn entries(b: &Broker) -> u32 {
    b.transact(|db| Ok(db.query_row("SELECT COUNT(*) FROM scoped_journal", [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn a_complete_audit_is_required_before_posting_and_retry_never_changes_a_real_account() {
    let (a, b, c) = two();
    let (h, p) = (&a.broker, &b.broker);
    let before = |b: &Broker, m: &str| {
        b.transact(|db| {
            let member = require_member(db, m)?;
            Ok((
                member.account.ncu,
                member.open_cases,
                store::reserved_ncu(db, m)?,
            ))
        })
        .unwrap()
    };
    let author = &a.owner.member;
    let provider = &c.trial.selection.route.willing.body.writer.member;
    let initial = (before(h, author), before(p, provider));
    assert!(h.post_scoped_trial(&c.trial).is_err());
    let w = c.observe(h, p).unwrap();
    c.accept(h, p, &w).unwrap();
    let first = c.ballot(&a, &b, 61, 0.0);
    c.count(h, p, &first).unwrap();
    assert!(h.post_scoped_trial(&c.trial).is_err());
    let second = c.ballot(&a, &b, 62, 100.0);
    c.count(h, p, &second).unwrap();
    assert!(h.post_scoped_trial(&c.trial).is_err());
    assert_eq!(entries(h), 0);
    let third = c.ballot(&a, &b, 63, 0.0);
    c.count(h, p, &third).unwrap();
    let posted = reopen(h).post_scoped_trial(&c.trial).unwrap();
    assert_eq!(posted.body.number, 1);
    assert_eq!(posted.body.writer_ncu, 1.25);
    assert_eq!(posted.body.scores_ncu, [1.25, 0.0, 1.25]);
    assert_eq!(posted.body.cost(), Some(3.75));
    assert!(posted.authentic(&a.owner.guild.key));
    assert_eq!(h.post_scoped_trial(&c.trial).unwrap(), posted);
    assert_eq!((entries(h), entries(p)), (1, 0));
    assert_eq!(initial, (before(h, author), before(p, provider)));
    assert!(p.post_scoped_trial(&c.trial).is_err());
    h.transact(|db| {
        db.execute("UPDATE scoped_samples SET output=x'0a'", [])?;
        Ok(())
    })
    .unwrap();
    assert!(h.post_scoped_trial(&c.trial).is_err());
    assert_eq!(entries(h), 1);
}

#[test]
fn a_refuted_answer_pays_deciding_scores_only_and_three_disagreements_do_not_post() {
    for level in [100.0, 5.0] {
        let (a, b, c) = two();
        let (h, p) = (&a.broker, &b.broker);
        let w = c.observe(h, p).unwrap();
        c.accept(h, p, &w).unwrap();
        for (n, score) in [(61, 0.0), (62, 100.0), (63, level)] {
            let vote = c.ballot(&a, &b, n, score);
            c.count(h, p, &vote).unwrap();
        }
        let result = h.post_scoped_trial(&c.trial);
        if level == 100.0 {
            let entry = result.unwrap().body;
            assert_eq!(
                (entry.writer_ncu, entry.total_ncu, entry.verified),
                (0.0, 0.0, false)
            );
            assert_eq!(entry.scores_ncu, [0.0, 1.25, 1.25]);
        } else {
            assert!(result.is_err());
            assert_eq!(entries(h), 0);
        }
    }
}
