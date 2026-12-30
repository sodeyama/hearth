use super::*;
use super::{
    fixture::{ProofCase, two},
    panel::voter,
    witness::reopen,
};
use hearth_client::scoped::{Opinion, Vote};
use hearth_core::Score;

impl ProofCase {
    pub(super) fn ballot(&self, a: &Lab, b: &Lab, n: u8, level: f64) -> Opinion {
        self.ballot_with(a, b, n, |sample| {
            vec![Score::from([level, 0.0]); sample.len()]
        })
    }

    pub(super) fn ballot_with(
        &self,
        a: &Lab,
        b: &Lab,
        n: u8,
        score: impl FnOnce(&[u32]) -> Vec<Score>,
    ) -> Opinion {
        let (h, p) = (&a.broker, &b.broker);
        let who = voter(a, n);
        let question = self.ask(h, p, &who).unwrap();
        let consent = question.body.clone().sign(&key(n)).unwrap();
        let (task, output) = self.input(h, p, &who, &consent).unwrap();
        assert_eq!(output, self.out);
        let scores = score(&task.sample);
        assert_eq!(scores.len(), task.sample.len());
        let ordered: Vec<_> = task
            .sample
            .iter()
            .copied()
            .zip(scores.iter().copied())
            .collect();
        let result = task.result(&[], &[], &ordered).unwrap().digest().into();
        let vote = Vote {
            question: question.body.reference(),
            result,
            issued: Utc::now().timestamp_millis(),
        }
        .sign(&key(n))
        .unwrap();
        Opinion {
            task,
            question,
            consent,
            scores,
            vote,
        }
    }

    pub(super) fn count(&self, h: &Broker, p: &Broker, o: &Opinion) -> Result<bool> {
        p.count_scoped_vote(
            h,
            &self.rig.offer(&|| self.rig.local()),
            &self.trial,
            &o.question.body.auditor,
            o,
        )
    }

    pub(super) fn verified(&self, a: &Lab, b: &Lab) {
        let (h, p) = (&a.broker, &b.broker);
        let w = self.observe(h, p).unwrap();
        self.accept(h, p, &w).unwrap();
        for n in [61, 62] {
            let vote = self.ballot(a, b, n, 0.0);
            assert!(self.count(h, p, &vote).unwrap());
        }
    }
}

#[test]
fn a_third_question_requires_recorded_disagreement_and_no_member_gets_two_votes() {
    let (a, b, c) = two();
    let (h, p) = (&a.broker, &b.broker);
    let w = c.observe(h, p).unwrap();
    c.accept(h, p, &w).unwrap();
    let one = c.ballot(&a, &b, 61, 0.0);
    let mut bad = one.clone();
    bad.scores[0].foreign = 0.01;
    assert!(c.count(h, p, &bad).is_err());
    assert!(c.count(h, p, &one).unwrap());
    assert!(!c.count(&reopen(h), &reopen(p), &one).unwrap());
    assert!(c.count(h, p, &bad).is_err());
    assert!(c.ask(h, p, &voter(&a, 61)).is_err());
    assert!(c.input(h, p, &voter(&a, 61), &one.consent).is_err());
    let two = c.ballot(&a, &b, 62, 100.0);
    assert!(c.count(h, p, &two).unwrap());
    let third = c.ballot(&a, &b, 63, 0.04);
    assert!(c.count(&reopen(h), p, &third).unwrap());
    assert!(!c.count(h, p, &one).unwrap());
    assert!(c.ask(h, p, &voter(&a, 62)).is_err());
    h.transact(|db| {
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM scoped_opinions", [], |r| r
                .get::<_, u32>(0))?,
            3
        );
        db.execute(
            "UPDATE scoped_opinions SET proof=?1 WHERE position=1",
            [serde_json::to_vec(&bad).unwrap()],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(c.count(h, p, &third).is_err());
}

#[test]
fn no_tie_break_or_replacement_after_two_agreeing_opinions() {
    let (a, b, c) = two();
    c.verified(&a, &b);
    assert!(
        c.ask(&reopen(&a.broker), &b.broker, &voter(&a, 63))
            .is_err()
    );
    assert!(a.broker.jobs().unwrap().is_empty());
}
