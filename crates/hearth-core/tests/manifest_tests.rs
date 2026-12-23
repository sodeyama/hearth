//! Tests for manifest fields introduced by RFC-0002 and RFC-0003.

use hearth_core::{ManifestError, parse_manifest_toml};

const EXAMPLE: &str = include_str!("../../../examples/gsm-hard-rlvr.hearth.toml");

/// Validation errors after replacing `from` with `to` in the example manifest.
fn violations(from: &str, to: &str) -> String {
    assert!(EXAMPLE.contains(from), "example no longer contains {from}");
    match parse_manifest_toml(&EXAMPLE.replace(from, to)) {
        Ok(_) => String::new(),
        Err(ManifestError::Validation(errors)) => errors.join("\n"),
        Err(other) => other.to_string(),
    }
}

#[test]
fn shards_cover_the_dataset_exactly() {
    let manifest = parse_manifest_toml(EXAMPLE).unwrap();
    assert_eq!(manifest.shard_count(), 42);
    assert_eq!(manifest.shard_items(0), 0..32);
    assert_eq!(manifest.shard_items(41), 1312..1319);
    assert!(manifest.shard_items(42).is_empty());
    assert!(manifest.shard_items(u32::MAX).is_empty());

    let covered: usize = (0..42).map(|i| manifest.shard_items(i).len()).sum();
    assert_eq!(covered, 1319);
}

#[test]
fn estimate_includes_spot_checks() {
    let manifest = parse_manifest_toml(EXAMPLE).unwrap();
    assert!((manifest.estimated_ncu() - 42.0 * 0.2 * 1.05).abs() < 1e-9);
}

#[test]
fn unknown_fields_are_errors() {
    let outdated = violations(
        "ncu_per_shard = 0.2",
        "ncu_per_shard = 0.2\nallow_apple_silicon = true",
    );
    assert!(outdated.contains("allow_apple_silicon"), "{outdated}");
    let typo = violations("tolerance = {", "tolerence = {");
    assert!(typo.contains("tolerence"), "{typo}");
}

#[test]
fn every_runtime_must_be_pinned_and_distinct() {
    let vllm = "ghcr.io/sodeyama/hearth-runtime-vllm@sha256:9f3c2d8a14b57e61a0f8c312e4b9d108c7a6b5e4d3c2b1a09f8e7d6c5b4a3210";
    let mlx = "ghcr.io/sodeyama/hearth-runtime-mlx@sha256:4b1d7e90c25f8a36d9e0b7c4f1a28365e7d4c3b2a19f80716253443526170819";
    assert!(violations(mlx, "ghcr.io/x/mlx:latest").contains("must be pinned"));
    assert!(violations(mlx, vllm).contains("duplicates"));
}

#[test]
fn prices_and_tolerances_must_be_usable_numbers() {
    for bad in ["nan", "inf", "0.0", "-1.0"] {
        let found = violations("ncu_per_shard = 0.2", &format!("ncu_per_shard = {bad}"));
        assert!(found.contains("ncu_per_shard"), "{bad}: {found}");
    }
    for bad in ["nan", "inf", "-0.1"] {
        let found = violations("epsilon = 0.1", &format!("epsilon = {bad}"));
        assert!(found.contains("epsilon"), "{bad}: {found}");
    }
    assert!(violations("dataset_items = 1319", "dataset_items = 0").contains("dataset_items"));
}

#[test]
fn a_model_revision_cannot_move() {
    let pinned = "a09a35458c702b33eeacc393d103063234e8bc28";
    for bad in ["main", "v1.0", "a09a354", &pinned.to_uppercase()] {
        let found = violations(pinned, bad);
        assert!(found.contains("full 40-character commit hash"), "{bad}");
    }
}
