use super::*;
use super::{
    artifact::{finish, request},
    batch::batch,
    panel::voter,
    witness::reopen,
};
use hearth_client::scoped::{Artifact, Report};

pub(super) struct Publication {
    pub a: Lab,
    pub job: String,
    pub observer: Account,
    pub artifact: Signed<Artifact>,
    pub bytes: Vec<u8>,
}

impl Publication {
    pub(super) fn new() -> Self {
        let a = Lab::new();
        let b = Lab::for_domain("away.example");
        let doc = locks::link(&a.broker, &b.broker);
        let work = batch(&a, &b, &doc, true);
        let observer = participant(&a, 77);
        let job = work[0].rig.job.clone();
        for c in &work {
            finish(&a, &b, c);
        }
        let req = request(&a, &work[0], 5);
        let (artifact, bytes) = a.broker.fetch_scoped_trial(&a.owner, &job, &req).unwrap();
        Self {
            a,
            job,
            observer,
            artifact,
            bytes,
        }
    }
    pub(super) fn claim(&self) -> Signed<Report> {
        Report {
            artifact: self.artifact.body.reference(),
            path: "records/output.jsonl".into(),
            revision: "f4".repeat(20),
            issued: Utc::now().timestamp_millis(),
        }
        .sign(&key(2))
        .unwrap()
    }
}

#[test]
fn recording_a_report_does_not_settle_collateral_or_delegate_the_observer_role() {
    let p = Publication::new();
    let h = &p.a.broker;
    let (f, id) = (&p.artifact, &p.job);
    assert_eq!(f.body.bytes as usize, p.bytes.len());
    let start = |who: &Account| h.prepare_trial_publication(id, f, who);
    assert!(start(&p.a.owner).is_err());
    assert!(start(&voter(&p.a, 61)).is_err());
    let before = p.claim();
    assert!(h.report_scoped_trial(&p.a.owner, id, &before).is_err());
    assert!(start(&p.observer).unwrap());
    assert!(!start(&p.observer).unwrap());
    assert!(start(&participant(&p.a, 78)).is_err());
    let report = p.claim();
    assert!(h.report_scoped_trial(&p.observer, id, &report).is_err());
    assert!(h.report_scoped_trial(&p.a.owner, id, &report).unwrap());
    assert!(
        !reopen(h)
            .report_scoped_trial(&p.a.owner, id, &report)
            .unwrap()
    );
    let mut replaced = report.body;
    replaced.revision = "ab".repeat(20);
    assert!(
        h.report_scoped_trial(&p.a.owner, id, &replaced.sign(&key(2)).unwrap())
            .is_err()
    );
    h.transact(|db| {
        let counts: (u32, u32, u32) = db.query_row(
            "SELECT (SELECT COUNT(*) FROM scoped_escrows),(SELECT COUNT(*) FROM scoped_reports),
             (SELECT COUNT(*) FROM scoped_observations)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(counts, (1, 1, 0));
        assert_eq!(require_member(db, &p.a.owner.member)?.account.ncu, 0.0);
        Ok(())
    })
    .unwrap();
}
