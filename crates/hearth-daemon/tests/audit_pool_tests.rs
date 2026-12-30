mod home;

use chrono::Duration;
use hearth_client::api::LeaseRequest;
use hearth_core::WorkloadPrimitive;
use hearth_daemon::{AuditPool, Broker};
use home::*;

fn count(h: &Home, job: &str, shard: u32) -> AuditPool {
    Broker::audit_pool(&h.config, job, shard, t0()).unwrap()
}

#[test]
fn the_local_count_matches_the_primary_lending_threshold_without_reserving_work() {
    for awake in 0..=4 {
        let h = guild(awake);
        assert!(h.lease(&h.alice, t0()).is_none());
        let job = h.submit(&manifest("shared", 2));
        let before = h.reserved();
        let report = count(&h, &job, 0);
        assert_eq!(count(&h, &job, 0), report);
        assert_eq!(report.eligible, awake);
        assert_eq!(report.shortfall(), 3_usize.saturating_sub(awake));
        assert_eq!(
            report.report(),
            serde_json::json!({
                "version":1,"ok":true,"shard":0,"required":3,"eligible":awake,
                "shortfall":report.shortfall(),"observed_ms":t0().timestamp_millis(),"authorized":false
            })
        );
        assert_eq!(h.read::<u32>("SELECT count(*) FROM leases"), 0);
        assert_eq!(h.reserved(), before);
        assert_eq!(h.lend(&bob(), t0()).is_some(), report.shortfall() == 0);
    }
}

#[test]
fn two_runtimes_never_double_the_pool_and_one_bad_shard_does_not_poison_another() {
    let h = guild(4);
    let both = format!("runtimes = [\"{CUDA}\", \"{MLX}\"]");
    let text = manifest("two", 2).replace(&format!("runtimes = [\"{CUDA}\"]"), &both);
    let job = h.submit(&text);
    assert_eq!(count(&h, &job, 0).eligible, 4);
    h.open_case(&h.members[3]);
    assert_eq!(count(&h, &job, 0).eligible, 3);
    let m = &h.members[0];
    h.past(&m.id(), (&job, 0), "outvoted", false, t0());
    h.past(&m.id(), (&job, 0), "lapsed", true, t0());
    assert_eq!(count(&h, &job, 0).eligible, 2);
    assert_eq!(count(&h, &job, 1).eligible, 3);
    assert_eq!(h.lend(&bob(), t0()).unwrap().shard_index, 1);
}

#[test]
fn a_previous_peer_score_excludes_the_same_member_only_on_the_affected_shard() {
    let h = guild(3);
    let job = h.submit(&manifest("foreign", 3));
    for (i, value) in [(0, "github:other"), (1, "github:M2")] {
        h.past(AWAY, (&job, i), "released", true, t0());
        h.db()
            .execute(
                "UPDATE leases SET worker_id=?1 WHERE shard_index=?2",
                rusqlite::params![format!("{value}@{AWAY}"), i],
            )
            .unwrap();
    }
    h.db()
        .execute(
            "UPDATE leases SET worker_key=?1 WHERE shard_index=0",
            [&h.members[0].identity.public_key],
        )
        .unwrap();
    assert_eq!([0, 1, 2].map(|i| count(&h, &job, i).eligible), [2, 2, 3]);
    assert_eq!(h.lend(&zoe(), t0()).unwrap().shard_index, 2);
}

#[test]
fn exclude_each_current_member_matched_by_the_same_former_peer_scorer() {
    for (handle, eligible) in [("github:M2", 2), ("github:M1", 3), ("github:other", 3)] {
        let h = guild(4);
        let job = h.submit(&manifest("alias", 2));
        h.past(AWAY, (&job, 0), "released", true, t0());
        h.db()
            .execute(
                "UPDATE leases SET worker_key=?1,worker_id=?2 WHERE job_id=?3 AND shard_index=0",
                rusqlite::params![
                    &h.members[0].identity.public_key,
                    format!("{handle}@{AWAY}"),
                    job
                ],
            )
            .unwrap();
        h.past(&h.members[0].id(), (&job, 0), "lapsed", true, t0());
        assert_eq!(count(&h, &job, 0).eligible, eligible);
        assert_eq!(count(&h, &job, 1).eligible, 4);
        let loan = h.lend(&zoe(), t0()).unwrap();
        assert_eq!(loan.shard_index, u32::from(eligible < 3));
    }
}

#[test]
fn recent_offers_are_per_machine_and_expire_on_the_same_boundary_as_lending() {
    let h = guild(2);
    let third = &h.members[2];
    let small = LeaseRequest {
        vram_gb: 8,
        ..offer()
    };
    let different = LeaseRequest {
        primitives: vec![WorkloadPrimitive::EvalShard],
        ..offer()
    };
    for ad in [small, different] {
        assert!(h.lease_with(third, &ad, t0()).is_none());
    }
    let job = h.submit(&manifest("sample", 1));
    assert_eq!(count(&h, &job, 0).eligible, 2);
    let h = guild(3);
    let j = h.submit(&manifest("sample", 1));
    let check = |delta| {
        Broker::audit_pool(&h.config, &j, 0, t0() + delta)
            .unwrap()
            .eligible
    };
    assert_eq!(check(Duration::days(1) - Duration::milliseconds(1)), 3);
    assert_eq!(check(Duration::days(1)), 0);
    h.stay_awake(t0() + Duration::milliseconds(1));
    assert_eq!(count(&h, &j, 0).eligible, 0);
    assert_eq!(check(Duration::milliseconds(1)), 3);
    let mut changed = h.config.clone();
    changed.approved_runtimes = vec![MLX.to_owned()];
    assert_eq!(
        Broker::audit_pool(&changed, &j, 0, t0() + Duration::seconds(1))
            .unwrap()
            .eligible,
        0
    );
}

#[test]
fn a_poll_after_the_snapshot_cannot_turn_a_current_offer_into_a_future_one() {
    let h = guild(3);
    let job = h.submit(&manifest("clock", 1));
    let later = t0() + Duration::milliseconds(1);
    let report = Broker::audit_pool_with_clock(&h.config, &job, 0, || {
        h.stay_awake(later);
        t0()
    })
    .unwrap();
    assert_eq!(report.observed_ms, t0().timestamp_millis());
    assert_eq!(report.eligible, 3);
    assert_eq!(count(&h, &job, 0).eligible, 0);
    assert_eq!(
        Broker::audit_pool(&h.config, &job, 0, later)
            .unwrap()
            .eligible,
        3
    );
}

#[test]
fn a_local_snapshot_does_not_create_or_upgrade_a_database_or_guess_missing_state() {
    let h = guild(3);
    let missing = h.dir.path().join("other");
    let mut config = h.config.clone();
    config.data_dir = missing.clone();
    assert!(Broker::audit_pool(&config, &"a".repeat(32), 0, t0()).is_err());
    assert!(!missing.exists());
    let local = h.submit(&manifest("local", 1).replace("peers = true", ""));
    assert!(Broker::audit_pool(&h.config, &local, 0, t0()).is_err());
    let shared = h.submit(&manifest("experiment", 1));
    let check = || Broker::audit_pool(&h.config, &shared, 0, t0());
    assert!(check().is_ok());
    assert!(Broker::audit_pool(&h.config, &shared, 1, t0()).is_err());
    let db = h.db();
    let change = |s| {
        db.execute(s, [&shared]).unwrap();
    };
    change("UPDATE jobs SET cancelled=1 WHERE id=?1");
    assert!(check().is_err());
    change("UPDATE jobs SET cancelled=0 WHERE id=?1");
    change("UPDATE shards SET phase='audit' WHERE job_id=?1");
    assert!(check().is_err());
    change("UPDATE shards SET phase='primary' WHERE job_id=?1");
    assert!(check().is_ok());
    let mut other = h.config.clone();
    other.domain = "other.example".into();
    assert!(Broker::audit_pool(&other, &shared, 0, t0()).is_err());
    let signature: String = db
        .query_row("SELECT signature FROM jobs WHERE id=?1", [&shared], |r| {
            r.get(0)
        })
        .unwrap();
    change("UPDATE jobs SET signature='invalid' WHERE id=?1");
    assert!(check().is_err());
    db.execute(
        "UPDATE jobs SET signature=?1 WHERE id=?2",
        rusqlite::params![signature, shared],
    )
    .unwrap();
    assert!(check().is_ok());
    db.pragma_update(None, "user_version", 1).unwrap();
    assert!(check().is_err());
    assert_eq!(h.read::<u32>("PRAGMA user_version"), 1);
}

#[test]
#[ignore = "measure the read-only audit pool check with 10000 open shards"]
fn inspect_a_busy_audit_pool() {
    let h = guild_with(4, |c| c.policy.overdraft_limit_ncu = -100_000.0);
    let j = h.submit(&manifest("busy", 10_000));
    let open = || h.read::<u32>("SELECT count(*) FROM shards WHERE phase='primary'");
    assert_eq!(open(), 10_000);
    let start = std::time::Instant::now();
    for i in 0..100 {
        assert_eq!(count(&h, &j, i * 101).eligible, 4);
    }
    eprintln!(
        "100 operator checks, 10000 open shards: {:?}",
        start.elapsed()
    );
    assert_eq!(open(), 10_000);
    assert_eq!(h.read::<u32>("SELECT count(*) FROM leases"), 0);
    assert_eq!(h.lend(&bob(), t0()).unwrap().shard_index, 0);
}

#[test]
#[ignore = "measure lending with former peer work on 9999 open shards"]
fn inspect_a_busy_audit_pool_with_aliases() {
    let h = guild_with(4, |c| c.policy.overdraft_limit_ncu = -100_000.0);
    let j = h.submit(&manifest("busy", 10_000));
    assert_eq!(
        h.read::<u32>("SELECT count(*) FROM shards WHERE phase='primary'"),
        10_000
    );
    let inserted = h
        .db()
        .execute(
            "INSERT INTO leases (id, job_id, shard_index, worker_id, holder, worker_key,
             runtime, quoted_ncu, reserved_ncu, granted_at, expires_at, state, scoring)
         SELECT hex(randomblob(16)), job_id, shard_index, ?1, ?2, ?3,
             'r', 1, 0, 0, ?4, 'released', 1
         FROM shards WHERE shard_index<9999",
            rusqlite::params![
                format!("github:m2@{AWAY}"),
                AWAY,
                &h.members[0].identity.public_key,
                t0().timestamp_millis()
            ],
        )
        .unwrap();
    assert_eq!(inserted, 9999);
    assert_eq!(count(&h, &j, 0).eligible, 2);
    let start = std::time::Instant::now();
    let lease = h.lend(&zoe(), t0()).unwrap();
    eprintln!("Lending with 9999 excluded shards: {:?}", start.elapsed());
    assert_eq!(lease.shard_index, 9999);
}

#[test]
fn the_operator_command_reports_counts_without_creating_a_key_or_exposing_members() {
    let h = guild(2);
    let job = h.submit(&manifest("job", 1));
    h.db()
        .execute("UPDATE jobs SET submitted_at=1 WHERE id=?1", [&job])
        .unwrap();
    let dir = h.dir.path();
    let file = dir.join("guild.toml");
    let key = dir.join("data/broker.key");
    std::fs::rename(&key, dir.join("saved-test-key")).unwrap();
    let query = |id: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_hearthd"))
            .current_dir(dir)
            .env_clear()
            .args(["peer", "audit-pool", "--config"])
            .arg(&file)
            .args([id, "--shard", "0", "--json"])
            .output()
            .unwrap()
    };
    let out = query(&job);
    assert!(out.status.success() && out.stderr.is_empty());
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let at = result["observed_ms"].as_i64().unwrap();
    let now = chrono::DateTime::from_timestamp_millis(at).unwrap();
    let current = Broker::audit_pool(&h.config, &job, 0, now).unwrap();
    assert_eq!(result, current.report());
    assert_eq!(result["required"], 3);
    assert_eq!(result["authorized"], false);
    let failed = query(&"f".repeat(32));
    assert!(!failed.status.success());
    let msg: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(
        msg,
        serde_json::json!({"version":1,"ok":false,"error":"unavailable"})
    );
    assert!(!key.exists());
    assert_eq!(h.read::<u32>("SELECT count(*) FROM leases"), 0);
}
