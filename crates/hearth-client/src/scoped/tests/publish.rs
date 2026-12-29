use super::*;
use hearth_core::Finding as PublicFinding;

#[test]
fn a_signed_report_cannot_prove_its_own_publication() {
    let (job, bytes, receipt) = fetch::artifact();
    let a = &receipt.body;
    let claim = Report {
        artifact: a.reference(),
        path: "results/data.jsonl".into(),
        revision: "ac".repeat(20),
        issued: 181000,
    };
    let report = claim.clone().sign(&key(2)).unwrap();
    assert!(report.reported(&receipt, &job, 181100));
    for bad in [
        Report {
            path: "../elsewhere".into(),
            ..claim.clone()
        },
        Report {
            revision: "main".into(),
            ..claim.clone()
        },
        Report {
            artifact: a.digest.clone(),
            ..claim.clone()
        },
        Report {
            issued: 179999,
            ..claim.clone()
        },
    ] {
        assert!(!bad.sign(&key(2)).unwrap().reported(&receipt, &job, 181100));
    }
    let file = PublicFile {
        target: &a.target,
        path: &claim.path,
        revision: &claim.revision,
        license: &a.license,
        bytes: &bytes,
    };
    let see = |v| {
        Observation::simulate(a, &claim, v, 182000)
            .unwrap()
            .sign(&key(80))
            .unwrap()
    };
    let check = |s: &Signed<Observation>, v| {
        s.simulated_finding(&key(80).public_key(), a, &claim, v, 181100, 183000)
    };
    assert!(matches!(
        check(&see(None), None),
        Some(PublicFinding::Undecided(_))
    ));
    assert!(check(&see(None), Some(file)).is_none());
    let observation = see(Some(file));
    assert_eq!(
        check(&observation, Some(file)),
        Some(PublicFinding::Confirmed)
    );
    assert!(check(&observation, None).is_none());
    for other in [
        PublicFile {
            bytes: b"partial",
            ..file
        },
        PublicFile {
            license: "other",
            ..file
        },
    ] {
        assert!(check(&observation, Some(other)).is_none());
        assert!(matches!(
            check(&see(Some(other)), Some(other)),
            Some(PublicFinding::Refuted(_))
        ));
    }
    assert!(
        Observation::simulate(
            a,
            &claim,
            Some(PublicFile {
                revision: "main",
                ..file
            }),
            182000
        )
        .is_none()
    );
    let wrong = observation.body.sign(&key(2)).unwrap();
    assert!(check(&wrong, Some(file)).is_none());
}
