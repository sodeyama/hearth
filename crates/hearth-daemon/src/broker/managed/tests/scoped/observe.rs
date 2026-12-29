use super::*;
use super::{promise::Publication, witness::reopen};
use hearth_client::scoped::{Observation, PublicFile, Report};
use hearth_core::{EscrowStatus, ReportVerdict};
#[derive(serde::Deserialize)]
struct Hold {
    balance: hearth_core::Account,
    escrow: hearth_core::OpennessEscrow,
}

impl Publication {
    fn report(&self) -> Signed<Report> {
        let h = &self.a.broker;
        h.prepare_trial_publication(&self.job, &self.artifact, &self.observer)
            .unwrap();
        let report = self.claim();
        h.report_scoped_trial(&self.a.owner, &self.job, &report)
            .unwrap();
        report
    }
    fn file<'a>(&'a self, r: &'a Report) -> PublicFile<'a> {
        PublicFile {
            target: &self.artifact.body.target,
            path: &r.path,
            revision: &r.revision,
            license: &self.artifact.body.license,
            bytes: &self.bytes,
        }
    }
    fn final_hold(&self) -> Hold {
        self.a
            .broker
            .transact(|db| {
                let bytes = db.query_row(
                    "SELECT settled FROM scoped_observations WHERE settled IS NOT NULL",
                    [],
                    |r| r.get::<_, Vec<u8>>(0),
                )?;
                assert_eq!(
                    db.query_row(
                        "SELECT COUNT(*) FROM scoped_observations WHERE settled IS NOT NULL",
                        [],
                        |r| r.get::<_, u32>(0)
                    )?,
                    1
                );
                let real = require_member(db, &self.a.owner.member)?;
                assert_eq!(real.account.ncu, 0.0);
                assert!(!real.account.suspended);
                Ok(serde_json::from_slice::<Hold>(&bytes).unwrap())
            })
            .unwrap()
    }
}

#[test]
fn an_outage_after_the_deadline_does_not_forfeit_or_complete_a_trial() {
    let p = Publication::new();
    let h = &p.a.broker;
    let report = p.report();
    let file = p.file(&report.body);
    let at = p.artifact.body.deadline + 86400000;
    let observe = |v, when| {
        Observation::simulate(&p.artifact.body, &report.body, v, when)
            .unwrap()
            .sign(&key(77))
            .unwrap()
    };
    let missing = observe(None, at);
    let retry = h.observe_trial_at(&p.job, &missing, None, || at).unwrap();
    let ReportVerdict::CheckAgain { at: due, .. } = retry else {
        panic!("an outage must remain pending")
    };
    let next = due.timestamp_millis();
    let early = observe(Some(file), next - 1);
    assert!(
        h.observe_trial_at(&p.job, &early, Some(file), || next)
            .is_err()
    );
    let valid = observe(Some(file), next);
    let wrong = valid.body.clone().sign(&key(2)).unwrap();
    assert!(
        h.observe_trial_at(&p.job, &wrong, Some(file), || next)
            .is_err()
    );
    let bad = PublicFile {
        bytes: b"changed",
        ..file
    };
    assert!(
        h.observe_trial_at(&p.job, &valid, Some(bad), || next)
            .is_err()
    );
    for db in [reopen(h), reopen(h)] {
        assert_eq!(
            db.observe_trial_at(&p.job, &valid, Some(file), || next)
                .unwrap(),
            ReportVerdict::Settle
        );
    }
    assert!(
        h.observe_trial_at(&p.job, &observe(Some(file), next + 1), Some(file), || next
            + 1)
            .is_err()
    );
    let held = p.final_hold();
    assert_eq!(held.escrow.status, EscrowStatus::Settled);
    assert_eq!(held.escrow.published_digest, Some(p.artifact.body.digest));
    assert_eq!(held.balance.ncu, 0.0);
}

#[test]
fn a_real_discrepancy_in_the_fixture_needs_both_a_grace_period_and_an_expired_deadline() {
    let p = Publication::new();
    let report = p.report();
    let bad = PublicFile {
        license: "other",
        ..p.file(&report.body)
    };
    let check = |now| {
        let evidence = Observation::simulate(&p.artifact.body, &report.body, Some(bad), now)
            .unwrap()
            .sign(&key(77))
            .unwrap();
        p.a.broker
            .observe_trial_at(&p.job, &evidence, Some(bad), || now)
            .unwrap()
    };
    assert!(matches!(
        check(Utc::now().timestamp_millis() + 1_000),
        ReportVerdict::CheckAgain { .. }
    ));
    assert!(matches!(
        check(p.artifact.body.deadline),
        ReportVerdict::CheckAgain { .. }
    ));
    assert!(matches!(
        check(p.artifact.body.deadline + 86_400_000),
        ReportVerdict::Forfeit { .. }
    ));
    let trial = p.final_hold();
    assert_eq!(trial.escrow.status, EscrowStatus::Forfeited);
    assert!(trial.balance.suspended);
}
