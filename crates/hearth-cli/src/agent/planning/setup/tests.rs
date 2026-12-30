use super::*;
use crate::agent::brief;
use hearth_cli::setup::settings::Profile;

#[test]
fn local_gaps_are_typed_and_never_imply_live_access() {
    let profile = Profile {
        roles: [Role::Controller, Role::Console, Role::Worker].into(),
        ..Default::default()
    };
    let mut roles = BTreeMap::new();
    for row in diagnose::checks(&profile, None).unwrap() {
        let role = serde_json::from_value(row["role"].clone()).unwrap();
        roles.insert(role, project(role, &row).unwrap());
    }
    assert!(roles[&Role::Controller].contains(&Gap::GuildDomain));
    assert!(roles[&Role::Console].contains(&Gap::MemberIdentity));
    for gap in [
        Gap::SharingOff,
        Gap::ExecutionEnrollmentRequired,
        Gap::HostUnverified,
    ] {
        assert!(roles[&Role::Worker].contains(&gap));
    }
    let mut row = json!({"missing":[],"blocked_by":["unsupported_runtime"],"private":"keep out"});
    assert_eq!(
        project(Role::Worker, &row).unwrap(),
        [Gap::UnsupportedRuntime, Gap::HostUnverified]
    );
    row["blocked_by"] = json!(["unknown"]);
    assert!(project(Role::Worker, &row).is_err());
    assert!(
        Guidance::Profile {
            roles: roles.clone()
        }
        .valid()
    );
    roles
        .get_mut(&Role::Worker)
        .unwrap()
        .retain(|g| *g != Gap::SharingOff);
    assert!(!Guidance::Profile { roles }.valid());
}

#[test]
fn distinguish_legacy_help_without_exposing_it_or_granting_other_reads() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("help");
    let mut doc = json!({"version":1,"ok":true,"data":{"commands":["private"],"capabilities":{"profile_format":1,"worker_diagnostics_version":1}}});
    for (version, next) in [(0, "update_cli"), (1, "check_local_profiles")] {
        if version == 1 {
            doc["data"]["capabilities"]["agent_setup_version"] = json!(1);
        }
        std::fs::write(&file, doc.to_string()).unwrap();
        let out = dir.path().join(next);
        let expiry = handoff(None, Some(&file), &out).unwrap();
        assert!(handoff(None, Some(&file), &out).is_err());
        let mut s = Summary::read(&out).unwrap();
        assert!(!serde_json::to_string(&s).unwrap().contains("private"));
        assert!(s.check(expiry - 1));
        assert!(!s.check(expiry));
        assert!(!s.check(s.observed_at - 1));
        let v = brief::read(Some(&s)).unwrap();
        assert_eq!(v["next_action"], next);
        assert!(brief::text(&v).unwrap().contains("Offline"));
        assert!(Request::ListJobs {}.respond(Some(&s)).is_err());
        assert!(
            serde_json::from_value::<Request>(json!({"op":"hearth_get_setup","profile":"other"}))
                .is_err()
        );
        s.live = true;
        assert!(!s.check(expiry - 1));
        s.live = false;
        s.expires_at += 1;
        assert!(!s.check(expiry - 1));
    }
}

#[test]
fn distinguish_release_help_from_damage_and_reject_mixed_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("help");
    let file = dir.path().join("view");
    let raw = include_str!("v010-help.txt");
    std::fs::write(&source, raw).unwrap();
    handoff(None, Some(&source), &file).unwrap();
    let s = Summary::read(&file).unwrap();
    assert_eq!(brief::read(Some(&s)).unwrap()["next_action"], "update_cli");
    for field in ["job", "proposal", "decision", "stop"] {
        let mut v = serde_json::to_value(&s).unwrap();
        v[field] = Value::Null;
        assert!(Summary::decode(&serde_json::to_vec(&v).unwrap()).is_err());
    }
    for text in [
        "Usage: hearth <COMMAND>".to_string(),
        raw.replace("hearth tui", "other tui"),
        "{\"version\":1".into(),
    ] {
        std::fs::write(&source, text).unwrap();
        assert!(catalog(&source).is_err());
    }
}
