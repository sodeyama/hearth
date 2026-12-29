use super::*;
use crate::invitation::Transcript;

pub(super) struct Lab {
    pub file: Submission,
    pub s: Selection,
    pub doc: Transcript,
    pub budget: Committed,
    pub approval: Signed<Rehearsal>,
}

impl Lab {
    pub(super) fn new() -> Self {
        let (file, s, doc) = selection::selected();
        let job = file.verify(file.requester(), 98100).unwrap();
        let charge = Charge::shard(&job, s.choice.body.shard).unwrap();
        let w = &s.route.willing.body;
        let issue = |issuer, n| {
            Terms {
                route: s.route.reference(),
                issuer,
                max_open: 3,
                exposure_ncu: 10.0,
                issued: 121000,
                expires: 138000,
            }
            .sign(&key(n))
            .unwrap()
        };
        let limits = Limits {
            home: issue(w.requester.guild.clone(), 10),
            provider: Some(issue(w.writer.guild.clone(), 20)),
        };
        let pledge = Pledge::quote(&s, &limits, charge, 122000)
            .unwrap()
            .sign(&key(20))
            .unwrap();
        let commitment = Commitment {
            pledge: pledge.body.reference(),
            issued: 123000,
        }
        .sign(&key(10))
        .unwrap();
        let approval = Rehearsal {
            commitment: commitment.body.reference(),
            id: "11".repeat(16),
            issued: 124000,
            expires: 137000,
        }
        .sign(&key(2))
        .unwrap();
        let budget = Committed {
            preparation: Preparation { limits, pledge },
            commitment,
        };
        Self {
            file,
            s,
            doc,
            budget,
            approval,
        }
    }
    pub(super) fn archive(&self) -> Archive<'_> {
        Archive {
            file: &self.file,
            recorded: 98100,
            link: Some(&self.doc),
            selection: &self.s,
            budget: &self.budget,
            rehearsal: &self.approval,
        }
    }
    pub(super) fn replay(&self) -> Replay<'_> {
        self.archive()
            .check(
                self.file.requester(),
                &self.s.route.willing.body.writer,
                140000,
            )
            .unwrap()
    }
}

#[test]
fn require_a_separate_rehearsal_signature_bound_to_the_actual_commitment() {
    let l = Lab::new();
    let a = l.archive();
    let writer = &l.s.route.willing.body.writer;
    let me = l.file.requester();
    let check = |v: &Archive<'_>| v.check(me, writer, 160000).is_some();
    assert!(check(&a));
    assert!(a.check(me, me, 150000).is_none());
    assert!(a.check(me, writer, 123999).is_none());
    let replay = l.replay();
    assert_eq!(replay.job().id(), l.s.choice.body.job);
    assert!(replay.observed(124000));
    assert!(!replay.observed(137000));
    assert!(!check(&Archive {
        link: None,
        ..l.archive()
    }));
    for (key_id, issued, expires, tag) in [
        (3, 124000, 137000, l.approval.body.commitment.clone()),
        (2, 122999, 137000, l.approval.body.commitment.clone()),
        (2, 124000, 138001, l.approval.body.commitment.clone()),
        (
            2,
            124000,
            137000,
            l.budget.preparation.pledge.body.reference(),
        ),
    ] {
        let wrong = Rehearsal {
            commitment: tag,
            id: "11".repeat(16),
            issued,
            expires,
        }
        .sign(&key(key_id))
        .unwrap();
        assert!(!check(&Archive {
            rehearsal: &wrong,
            ..l.archive()
        }));
    }
    let mut broken = l.budget.clone();
    broken.commitment.body.issued = 122999;
    assert!(!check(&Archive {
        budget: &broken,
        ..l.archive()
    }));
}
