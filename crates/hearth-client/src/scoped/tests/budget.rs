use super::*;

#[test]
fn both_terms_are_required_and_neither_can_extend_the_assignment() {
    let (_, s, _) = selection::selected();
    let w = &s.route.willing.body;
    let terms = |issuer, n| {
        Terms {
            route: s.route.reference(),
            issuer,
            max_open: 2,
            exposure_ncu: 5.0,
            issued: 115000,
            expires: 138000,
        }
        .sign(&key(n))
        .unwrap()
    };
    let local = terms(w.requester.guild.clone(), 10);
    let remote = terms(w.writer.guild.clone(), 20);
    let caps = Limits {
        home: local.clone(),
        provider: Some(remote.clone()),
    };
    assert!(!caps.covers_route(&s.route, 114999));
    assert!(caps.covers_route(&s.route, 115000));
    assert!(caps.covers_route(&s.route, 120999));
    assert!(caps.covers_route(&s.route, 137999));
    assert!(!caps.covers_route(&s.route, 138000));
    assert!(caps.covers(&s, 125000));
    assert!(!caps.covers(&s, 120999));
    assert!(!caps.covers(&s, 138000));
    assert_eq!(caps.expires(), 138000);
    for provider in [None, Some(local.clone())] {
        let wrong = Limits {
            home: local.clone(),
            provider,
        };
        assert!(!wrong.covers_route(&s.route, 125000));
        assert!(!wrong.covers(&s, 125000));
    }
    for bad in [
        Terms {
            exposure_ncu: -0.0,
            ..remote.body.clone()
        },
        Terms {
            max_open: 0,
            ..remote.body.clone()
        },
        Terms {
            issued: 109999,
            ..remote.body.clone()
        },
        Terms {
            expires: s.route.expires() + 1,
            ..remote.body.clone()
        },
        Terms {
            route: "ff".repeat(32),
            ..remote.body.clone()
        },
    ] {
        let wrong = Limits {
            home: local.clone(),
            provider: Some(bad.sign(&key(20)).unwrap()),
        };
        assert!(!wrong.covers_route(&s.route, 125000));
        assert!(!wrong.covers(&s, 125000));
    }
    let repayment = Terms {
        exposure_ncu: 0.0,
        ..remote.body
    }
    .sign(&key(20))
    .unwrap();
    assert!(
        Limits {
            home: local,
            provider: Some(repayment)
        }
        .covers(&s, 125000)
    );
}

#[test]
fn charge_uses_the_real_last_shard_and_the_full_shard_denominator() {
    let s = submission();
    let raw = s
        .manifest
        .replace("dataset_items = 16", "dataset_items = 13");
    let author = Credentials::new("github:alice", "home.example", key(2));
    let d = ScopeDraft::preview(&raw, s.requester()).unwrap();
    let approval = ScopeApproval::approve(
        &raw,
        &author,
        &s.requester().guild.key,
        &d.review.reference(),
    )
    .unwrap();
    let job = approval.verify(&raw, s.requester()).unwrap();
    let first = Charge::shard(&job, 0).unwrap();
    let last = Charge::shard(&job, 3).unwrap();
    assert_eq!(last.writer_ncu, first.writer_ncu);
    assert!(last.scores_ncu <= first.scores_ncu);
    assert!((first.total() * 3.0 + last.total() - d.quote.estimated_ncu).abs() < 1e-12);
    assert!(Charge::shard(&job, 4).is_none());
    assert!(Charge::shard(&job, u32::MAX).is_none());
}
