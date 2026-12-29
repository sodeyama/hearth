use super::{fixture::two, journal::entries, witness::reopen};

#[test]
fn a_third_score_within_tolerance_of_both_earlier_scores_keeps_every_deciding_credit() {
    let (a, b, c) = two();
    let (h, p) = (&a.broker, &b.broker);
    let stated = c.trial.budget.preparation.pledge.body.charge.total();
    assert_eq!(stated, 3.75);
    let w = c.observe(h, p).unwrap();
    c.accept(h, p, &w).unwrap();
    for (n, level) in [(61, 0.0), (62, 0.08), (63, 0.04)] {
        let vote = c.ballot(&a, &b, n, level);
        assert!(c.count(h, p, &vote).unwrap());
        if n < 63 {
            assert!(h.post_scoped_trial(&c.trial).is_err());
        }
    }
    let post = reopen(h).post_scoped_trial(&c.trial).unwrap();
    assert_eq!(post.body.scores_ncu, [1.25, 1.25, 1.25]);
    assert_eq!(post.body.writer_ncu, 1.25);
    assert_eq!(post.body.total_ncu, 1.25);
    assert_eq!(post.body.cost(), Some(5.0));
    assert!(post.body.cost().unwrap() > stated);
    let ack = p.import_scoped_trial(h, &post).unwrap();
    assert!(h.acknowledge_scoped_post(&c.trial, &ack).unwrap());
    assert_eq!(reopen(p).import_scoped_trial(h, &post).unwrap(), ack);
    assert_eq!((entries(h), entries(p)), (1, 1));
}
