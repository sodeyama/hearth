//! Tests for manifest fields introduced by RFC-0002 to RFC-0004.

use hearth_core::{AuditMethod, GenerationParams, ManifestError, parse_manifest_toml};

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
    assert_eq!(manifest.shard_count(), 40);
    assert_eq!(manifest.shard_items(0), 0..33);
    assert_eq!(manifest.shard_items(39), 1287..1319);
    assert!(manifest.shard_items(40).is_empty());
    assert!(manifest.shard_items(u32::MAX).is_empty());

    let covered: usize = (0..40).map(|i| manifest.shard_items(i).len()).sum();
    assert_eq!(covered, 1319);
}

#[test]
fn estimate_includes_spot_checks() {
    let manifest = parse_manifest_toml(EXAMPLE).unwrap();
    // One shard in twenty is scored twice.
    let audits = 0.05 * 2.0 * (3.0 * 128.0 / 528.0);
    assert!((manifest.estimated_ncu() - 40.0 * 0.2 * (1.0 + audits)).abs() < 1e-9);
}

#[test]
fn unknown_fields_are_errors() {
    let outdated = violations(
        "ncu_per_shard = 0.2",
        "ncu_per_shard = 0.2\nallow_apple_silicon = true",
    );
    assert!(outdated.contains("allow_apple_silicon"), "{outdated}");
    let typo = violations("audit = ", "audits = ");
    assert!(typo.contains("audits"), "{typo}");
}

#[test]
fn every_runtime_must_be_pinned_and_distinct() {
    let runtimes = parse_manifest_toml(EXAMPLE).unwrap().workload.runtimes;
    let [vllm, mlx] = [&runtimes[0], &runtimes[1]];
    assert!(violations(mlx, "ghcr.io/x/mlx:latest").contains("must be pinned"));
    assert!(violations(mlx, vllm).contains("duplicates"));
}

#[test]
fn prices_must_be_usable_numbers() {
    for bad in ["nan", "inf", "0.0", "-1.0"] {
        let found = violations("ncu_per_shard = 0.2", &format!("ncu_per_shard = {bad}"));
        assert!(found.contains("ncu_per_shard"), "{bad}: {found}");
    }
    assert!(violations("dataset_items = 1319", "dataset_items = 0").contains("dataset_items"));
}

#[test]
fn a_publish_target_can_be_checked() {
    let target = "hf://datasets/sodeyama/gsm-hard-rollouts-04";
    for unusable in [
        "hf://",
        "hf://datasets/sodeyama",
        "https://example.org/data",
    ] {
        let errors = violations(target, unusable);
        assert!(
            errors.contains("must name one public repository"),
            "{errors}"
        );
    }
}

#[test]
fn a_model_revision_cannot_move() {
    let pinned = "a09a35458c702b33eeacc393d103063234e8bc28";
    for bad in ["main", "v1.0", "a09a354", &pinned.to_uppercase()] {
        let found = violations(pinned, bad);
        assert!(found.contains("full 40-character commit hash"), "{bad}");
    }
}

#[test]
fn generation_parameters_are_checked_at_submission() {
    let manifest = parse_manifest_toml(EXAMPLE).unwrap();
    let params = GenerationParams::from_workload(&manifest.workload).unwrap();
    assert_eq!(params.prompt_field, "input");
    assert_eq!((params.rollouts_per_prompt, params.max_tokens), (16, 2048));
    assert_eq!(params.seed, 0);

    let temperature = "temperature = 0.8";
    assert_eq!(violations(temperature, "temperature = 1"), "");
    for bad in ["-0.1", "2.1", "nan", "'hot'"] {
        let found = violations(temperature, &format!("temperature = {bad}"));
        assert!(found.contains("workload.params"), "{bad}: {found}");
    }
    for (from, to) in [
        ("max_tokens = 2048", "max_tokens = 0"),
        ("max_tokens = 2048", "max_token = 2048"),
        ("rollouts_per_prompt = 16", "rollouts_per_prompt = 257"),
        ("prompt_field = \"input\"", "prompt_field = \"\""),
    ] {
        assert!(violations(from, to).contains("workload.params"), "{to}");
    }
}

#[test]
fn a_verifier_is_known_and_names_the_answer() {
    let name = "hearth.verifiers.numeric_answer_v1";
    let unknown = violations(name, "lab.verifiers.mine_v1");
    assert!(unknown.contains("lab.verifiers.mine_v1"), "{unknown}");
    assert!(unknown.contains(name), "lists what exists: {unknown}");
    let unnamed = violations("answer_field = \"target\"", "answer_field = \"\"");
    assert!(unnamed.contains("answer_field"), "{unnamed}");
    let training = violations("\"rl.rollout\"", "\"train.local_step\"");
    assert!(training.contains("generates text"), "{training}");
}

#[test]
fn only_text_of_a_model_can_be_audited_by_likelihood() {
    let manifest = parse_manifest_toml(EXAMPLE).unwrap();
    assert_eq!(manifest.scheduling.audit, AuditMethod::Likelihood);
    let silent = EXAMPLE.replace("audit = \"likelihood\"", "");
    let silent = parse_manifest_toml(&silent).unwrap();
    assert_eq!(silent.scheduling.audit, AuditMethod::Rerun);
    let unknown = violations("audit = \"likelihood\"", "audit = \"trust\"");
    assert!(unknown.contains("trust"), "{unknown}");

    let training = violations("\"rl.rollout\"", "\"train.local_step\"");
    assert!(training.contains("audit = \"likelihood\""), "{training}");
    // An answer may be a single token.
    assert_eq!(violations("max_tokens = 2048", "max_tokens = 1"), "");
}

/// Both are part of every list of jobs, also of those that other Guilds read.
#[test]
fn names_have_a_length_that_others_can_bear() {
    let name = "name = \"gsm-hard-rlvr-sweep-04\"";
    let named = |name: &str| format!("name = \"{name}\"");
    assert_eq!(violations(name, &named(&"x".repeat(200))), "");
    assert_eq!(violations(name, &named("数学の問題")), "");
    for bad in [
        "x".repeat(201),
        "数".repeat(67),
        "a\\u001b[2J".into(),
        "a\\nb".into(),
    ] {
        let found = violations(name, &named(&bad));
        assert!(found.contains("metadata.name"), "{bad}: {found}");
    }

    let target = "hf://datasets/sodeyama/gsm-hard-rollouts-04";
    let sized = |bytes: usize| format!("hf://a/{}", "x".repeat(bytes - 7));
    assert_eq!(violations(target, &sized(256)), "");
    let found = violations(target, &sized(257));
    assert!(
        found.contains("publish_target must have at most"),
        "{found}"
    );
}

#[test]
fn a_job_stays_at_home_unless_its_manifest_says_otherwise() {
    assert!(!parse_manifest_toml(EXAMPLE).unwrap().scheduling.peers);
    let audit = "audit = \"likelihood\"";
    let shared = EXAMPLE.replace(audit, &format!("{audit}\npeers = true"));
    assert!(parse_manifest_toml(&shared).unwrap().scheduling.peers);
    // The other Guild could not check a verdict about bytes.
    for rerun in ["audit = \"rerun\"\npeers = true", "peers = true"] {
        let found = violations(audit, rerun);
        assert!(found.contains("scheduling.peers"), "{rerun}: {found}");
    }
}

/// Scoring a completion costs three times as much as writing it, but an audit looks at
/// 128 of them.
#[test]
fn a_score_never_costs_more_than_a_text() {
    let with_shards_of = |size: &str| {
        let text = EXAMPLE.replace("shard_size = 33", &format!("shard_size = {size}"));
        parse_manifest_toml(&text).unwrap()
    };
    let price = |size: &str, scored| {
        let manifest = with_shards_of(size);
        manifest.scoring_price(scored) / manifest.scheduling.ncu_per_shard
    };
    // There are 16 rollouts for each of 1,319 prompts.
    assert_eq!(price("1", 16), 1.0);
    assert_eq!(price("24", 128), 1.0);
    assert_eq!(price("48", 128), 0.5);
    assert_eq!(price("96", 128), 0.25);
    // Long texts, or a last shard that is smaller than the others.
    assert_eq!(price("96", 32), 0.0625);
    // An audit without a sample.
    assert_eq!(price("96", 1_536), 1.0);
    // A shard cannot have more items than there are.
    assert_eq!(with_shards_of("4000000000").completions(0), 21_104);
    assert_eq!(with_shards_of("1000").completions(1), 5_104);
    assert_eq!(with_shards_of("1000").completions(2), 0);
    // Two scores of a full shard, and of the last one with 16 completions.
    let ncu = with_shards_of("1318").scheduling.ncu_per_shard;
    let audit = |shard| with_shards_of("1318").audit_ncu(shard) / ncu;
    assert_eq!(audit(0), 2.0 * 3.0 * 128.0 / 21_088.0);
    assert_eq!(audit(1), 2.0 * 3.0 * 16.0 / 21_088.0);
}

#[test]
fn text_can_be_audited_without_a_verifier() {
    let verifier =
        "verifier = { name = \"hearth.verifiers.numeric_answer_v1\", answer_field = \"target\" }";
    let unverified = EXAMPLE
        .replace("\"rl.rollout\"", "\"eval.shard\"")
        .replace(verifier, "");
    let manifest = parse_manifest_toml(&unverified).unwrap();
    assert!(manifest.workload.verifier.is_none());
}
