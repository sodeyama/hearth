//! Integration tests verifying Hearth's core protocol invariants (RFC-0001).

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{Duration, TimeZone, Utc};
use hearth_core::{
    EscrowStatus, EscrowTerms, ExactDigestVerifier, FederationRouter, Guild, Identity, LedgerError,
    ManifestError, MetricToleranceVerifier, MutualCreditLedger, ShardReceipt, ShardSettlement,
    ShardStatus, ShardVerifier, WorkloadPrimitive, load_manifest, parse_manifest_toml,
};

fn example_manifest_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples")
        .join("gsm-hard-rlvr.hearth.toml")
}

#[test]
fn example_manifest_passes_all_invariants() {
    let manifest = load_manifest(example_manifest_path()).expect("example manifest must be valid");
    assert_eq!(manifest.metadata.name, "gsm-hard-rlvr-sweep-04");
    assert_eq!(manifest.workload.primitive, WorkloadPrimitive::RlRollout);
    assert_eq!(manifest.metadata.license, "Apache-2.0");
}

#[test]
fn rejects_anonymous_proprietary_and_unpinned_manifest() {
    let invalid_toml = r#"
api_version = "hearth/v1alpha1"
kind = "AsyncJob"

[metadata]
name = "secret-run"
author = "anon-user-99"
guild = "guild.example.org"
license = "Proprietary"

[artifact]
publish_target = "s3://private-bucket/weights"
publication_deadline_hours = 24

[workload]
primitive = "rl.rollout"
runtimes = ["ghcr.io/example/runtime:latest"]
model_uri = "hf://org/model"
model_revision = "main"
dataset_uri = "hf://org/data"
dataset_sha256 = "not-a-sha256"
dataset_items = 100

[scheduling]
shard_size = 16
min_vram_gb = 16
ncu_per_shard = 1.0
spot_check_rate = 0.05
"#;

    let err = parse_manifest_toml(invalid_toml).expect_err("invalid manifest must fail");
    let ManifestError::Validation(violations) = err else {
        panic!("expected validation error, got {err:?}");
    };

    let joined = violations.join("\n");
    assert!(
        joined.contains("anonymous"),
        "missing anonymous check: {joined}"
    );
    assert!(
        joined.contains("approved open license"),
        "missing license check: {joined}"
    );
    assert!(
        joined.contains("public open repository"),
        "missing publish target check: {joined}"
    );
    assert!(
        joined.contains("@sha256"),
        "missing digest pin check: {joined}"
    );
    assert!(
        joined.contains("deterministic workload.verifier"),
        "missing rl verifier check: {joined}"
    );
}

#[test]
fn positive_credit_decays_while_compute_debt_persists() {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    let mut ledger = MutualCreditLedger::default();

    ledger
        .credit_verified_work("github:alice@guild.a", 100.0, t0)
        .unwrap();
    let after_half_life = ledger.balance_of("github:alice@guild.a", t0 + Duration::days(30));
    assert!((after_half_life - 50.0).abs() < 1e-5);

    ledger
        .charge_compute("github:bob@guild.a", 10.0, t0)
        .unwrap();
    let debt_later = ledger.balance_of("github:bob@guild.a", t0 + Duration::days(60));
    assert!((debt_later - (-10.0)).abs() < 1e-5);
}

#[test]
fn openness_escrow_settles_on_release_and_forfeits_on_expiry() {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    let mut ledger = MutualCreditLedger::default();
    ledger
        .credit_verified_work("github:alice@guild.a", 20.0, t0)
        .unwrap();

    ledger
        .lock_openness_escrow(
            EscrowTerms {
                job_id: "job-1",
                requester_id: "github:alice@guild.a",
                collateral_ncu: 10.0,
                publish_target_uri: "hf://alice/open-dataset",
                license: "Apache-2.0",
                publication_window_hours: 24,
            },
            t0,
        )
        .unwrap();
    assert!((ledger.balance_of("github:alice@guild.a", t0) - 10.0).abs() < 1e-5);

    let settled = ledger
        .settle_openness_escrow("job-1", "sha256:abc123", t0 + Duration::hours(1))
        .unwrap();
    assert_eq!(settled.status, EscrowStatus::Settled);

    // Missed deadline forfeits collateral and suspends the requester.
    ledger
        .lock_openness_escrow(
            EscrowTerms {
                job_id: "job-2",
                requester_id: "github:alice@guild.a",
                collateral_ncu: 10.0,
                publish_target_uri: "hf://alice/never-published",
                license: "Apache-2.0",
                publication_window_hours: 24,
            },
            t0 + Duration::hours(2),
        )
        .unwrap();
    ledger
        .start_publication_window("job-2", t0 + Duration::hours(3))
        .unwrap();
    let expired = ledger
        .forfeit_expired_escrow("job-2", t0 + Duration::hours(30))
        .unwrap();
    assert_eq!(expired.status, EscrowStatus::Forfeited);
    assert!(ledger.is_suspended("github:alice@guild.a"));

    let blocked = ledger.lock_openness_escrow(
        EscrowTerms {
            job_id: "job-3",
            requester_id: "github:alice@guild.a",
            collateral_ncu: 5.0,
            publish_target_uri: "hf://alice/blocked",
            license: "MIT",
            publication_window_hours: 24,
        },
        t0 + Duration::hours(31),
    );
    assert!(matches!(blocked, Err(LedgerError::RequesterSuspended)));
}

#[test]
fn cross_guild_slashing_and_heterogeneous_tolerance_verification() {
    let now = Utc.with_ymd_and_hms(2026, 12, 23, 0, 0, 0).unwrap();
    let mut guild_a = Guild::new("guild.alpha.org");
    let mut guild_b = Guild::new("guild.beta.org");

    let req = Identity::new("github:sodeyama", &guild_a.domain, "ed25519:req");
    let wrk = Identity::new("github:peer", &guild_b.domain, "ed25519:wrk");
    let aud = Identity::new("orcid:0000-0001-2345-6789", &guild_a.domain, "ed25519:aud");

    guild_a.vouch_member(req.clone()).unwrap();
    guild_a.vouch_member(aud.clone()).unwrap();
    guild_b.vouch_member(wrk.clone()).unwrap();
    guild_a.peer_with(&guild_b.domain, 0.60, 50.0);

    let mut router = FederationRouter::new([guild_a, guild_b], 0.25);
    let runtime = format!(
        "ghcr.io/sodeyama/hearth-runtime-vllm@sha256:{}",
        "1".repeat(64)
    );
    let exact = ExactDigestVerifier::new(runtime.clone());

    let forged = ShardReceipt {
        job_id: "job-x".to_string(),
        shard_index: 0,
        worker: wrk.clone(),
        output_sha256: "0".repeat(64),
        ncu_claimed: 5.0,
        runtime_digest: runtime.clone(),
        signature: "sig".to_string(),
        metrics: BTreeMap::new(),
    };
    let audit = ShardReceipt {
        job_id: "job-x".to_string(),
        shard_index: 0,
        worker: aud.clone(),
        output_sha256: "1".repeat(64),
        ncu_claimed: 5.0,
        runtime_digest: runtime.clone(),
        signature: "sig".to_string(),
        metrics: BTreeMap::new(),
    };

    let status = router
        .settle_shard(
            ShardSettlement {
                requester_guild: "guild.alpha.org",
                requester_id: &req.canonical_id(),
                primitive: WorkloadPrimitive::EvalShard,
                primary: &forged,
                audit: Some(&audit),
            },
            &exact,
            now,
        )
        .unwrap();
    assert_eq!(status, ShardStatus::Disputed);
    assert_eq!(
        router.guilds["guild.beta.org"]
            .ledger
            .balance_of(&wrk.canonical_id(), now),
        0.0
    );

    let peering = &router.guilds["guild.alpha.org"].peers["guild.beta.org"];
    assert!((peering.trust_score - 0.35).abs() < 1e-5);
    // Trust fell below min_trust_threshold (0.40) -> peering auto-suspends.
    assert!(!peering.is_active());

    // Cross-hardware tolerance check (e.g., CUDA vs. Apple Silicon MLX FP variance).
    let tol = MetricToleranceVerifier::new(runtime.clone(), "pass_at_1", 1e-3);
    let r1 = ShardReceipt {
        metrics: BTreeMap::from([("pass_at_1".to_string(), 0.7120)]),
        ..forged
    };
    let r2 = ShardReceipt {
        metrics: BTreeMap::from([("pass_at_1".to_string(), 0.7124)]),
        ..audit
    };
    assert_eq!(tol.verify(&r1, Some(&r2)), ShardStatus::Verified);
}
