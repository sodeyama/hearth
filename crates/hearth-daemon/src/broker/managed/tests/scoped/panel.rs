use super::*;
use super::{
    assess::advertise,
    fixture::{ProofCase, two},
    witness::reopen,
};
use hearth_client::{managed::Task, scoped::Question};
use hearth_core::ShardOutput;

pub(super) fn voter(l: &Lab, n: u8) -> Account {
    Account {
        member: format!("github:member{n}@{}", l.owner.guild.domain),
        key: key(n).public_key(),
        guild: l.owner.guild.clone(),
    }
}

impl ProofCase {
    pub(super) fn ask(&self, h: &Broker, p: &Broker, who: &Account) -> Result<Signed<Question>> {
        p.ask_scoped_judge(
            h,
            &self.rig.offer(&|| self.rig.local()),
            &self.trial,
            who,
            &self.rig.route.willing.body.runtime,
        )
    }
    pub(super) fn input(
        &self,
        h: &Broker,
        p: &Broker,
        who: &Account,
        consent: &Signed<Question>,
    ) -> Result<(Task, ShardOutput)> {
        p.scoped_judge_input(
            h,
            &self.rig.offer(&|| self.rig.local()),
            &self.trial,
            who,
            consent,
        )
    }
}

#[test]
fn only_the_current_invited_judge_can_consent_to_inspect_the_sampled_answer() {
    let (a, b, c) = two();
    let (h, p) = (&a.broker, &b.broker);
    let member = voter(&a, 61);
    let alt = voter(&a, 62);
    let w = c.observe(h, p).unwrap();
    assert!(c.ask(h, p, &member).is_err());
    let sample = c.accept(h, p, &w).unwrap();
    assert!(c.ask(h, p, &a.owner).is_err());
    let extra = participant(&a, 64);
    advertise(&a, &extra, 1, 1);
    assert!(c.ask(h, p, &extra).is_err());
    advertise(&a, &extra, 3, 1);
    let q = c.ask(h, p, &member).unwrap();
    assert!(q.authentic(&a.owner.guild.key));
    assert_eq!(q, c.ask(&reopen(h), &reopen(p), &member).unwrap());
    assert!(c.ask(h, p, &alt).is_err());
    assert!(c.input(h, p, &member, &q).is_err());
    let mut bad = q.body.clone();
    bad.expires -= 1;
    assert!(
        c.input(h, p, &member, &bad.sign(&key(61)).unwrap())
            .is_err()
    );
    let consent = q.body.clone().sign(&key(61)).unwrap();
    assert!(c.input(h, p, &alt, &consent).is_err());
    let (task, bytes) = c.input(&reopen(h), p, &member, &consent).unwrap();
    assert_eq!(task.digest().as_ref(), Some(&q.body.task));
    assert_eq!(task.sample, sample.body.places);
    assert_eq!(bytes, c.out);
    h.transact(|db| {
        db.execute(
            "UPDATE members SET open_cases=1 WHERE id=?1",
            [&member.member],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(c.input(h, p, &member, &consent).is_err());
    assert!(c.ask(h, p, &member).is_err());
}
