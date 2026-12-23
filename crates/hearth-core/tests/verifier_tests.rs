//! Tests for result comparison and adjudication.

use std::collections::BTreeMap;

use hearth_core::{Comparison, Identity, ShardReceipt, ShardStatus, ShardVerifier, Verdict};

const CUDA: &str = "vllm@sha256:cuda";
const MLX: &str = "mlx@sha256:metal";

fn result(runtime: &str, output: &str, pass_rate: f64) -> ShardReceipt {
    ShardReceipt {
        lease_id: "lease".to_string(),
        job_id: "job".to_string(),
        shard_index: 0,
        worker: Identity::new("github:w", "guild.example", "unused"),
        runtime: runtime.to_string(),
        output_sha256: output.to_string(),
        metrics: BTreeMap::from([("pass_rate".to_string(), pass_rate)]),
        scores: vec![],
        signature: String::new(),
    }
}

fn verifier(comparison: Comparison) -> ShardVerifier {
    ShardVerifier::new(vec![CUDA.to_string(), MLX.to_string()], comparison)
}

fn tolerant() -> ShardVerifier {
    verifier(Comparison::Tolerance {
        metric: "pass_rate".to_string(),
        epsilon: 0.01,
    })
}

fn verified(agreeing: &[usize], outvoted: &[usize]) -> Verdict {
    Verdict::Verified {
        agreeing: agreeing.to_vec(),
        outvoted: outvoted.to_vec(),
    }
}

#[test]
fn exact_comparison_requires_the_same_runtime_and_output() {
    let exact = verifier(Comparison::Exact);
    let primary = result(CUDA, "a", 0.5);
    assert!(exact.agree(&primary, &result(CUDA, "a", 0.5)));
    assert!(!exact.agree(&primary, &result(CUDA, "b", 0.5)));
    assert!(!exact.agree(&primary, &result(MLX, "a", 0.5)));
}

#[test]
fn tolerance_lets_cuda_and_mlx_audit_each_other() {
    let primary = result(CUDA, "a", 0.712);
    let verifier = tolerant();
    assert_eq!(
        verifier.verify(&primary, Some(&result(MLX, "b", 0.716))),
        ShardStatus::Verified
    );
    assert_eq!(
        verifier.verify(&primary, Some(&result(MLX, "b", 0.740))),
        ShardStatus::Disputed
    );
}

#[test]
fn undeclared_runtimes_and_unusable_metrics_are_inadmissible() {
    let verifier = tolerant();
    assert!(!verifier.is_admissible(&result("other@sha256:x", "a", 0.5)));
    assert!(!verifier.is_admissible(&result(CUDA, "a", f64::NAN)));
    let mut silent = result(CUDA, "a", 0.5);
    silent.metrics.clear();
    assert!(!verifier.is_admissible(&silent));
    assert_eq!(verifier.verify(&silent, None), ShardStatus::Rejected);
}

#[test]
fn adjudication_follows_the_majority() {
    let exact = verifier(Comparison::Exact);
    let [a, b, c] = ["a", "b", "c"].map(|output| result(CUDA, output, 0.5));

    let judge = |receipts: &[&ShardReceipt], audited| {
        let receipts: Vec<_> = receipts.iter().map(|&receipt| receipt.clone()).collect();
        exact.adjudicate(&receipts, audited)
    };
    assert_eq!(judge(&[&a], false), verified(&[0], &[]));
    assert_eq!(judge(&[&a], true), Verdict::NeedsAudit);
    assert_eq!(judge(&[&a, &a], true), verified(&[0, 1], &[]));
    assert_eq!(judge(&[&a, &b], true), Verdict::NeedsTieBreak);
    assert_eq!(judge(&[&a, &b, &a], true), verified(&[0, 2], &[1]));
    assert_eq!(judge(&[&a, &b, &b], true), verified(&[1, 2], &[0]));
    assert_eq!(judge(&[&a, &b, &c], true), Verdict::Unresolved);
}

#[test]
fn a_tie_breaker_within_tolerance_of_both_blames_nobody() {
    let receipts = [0.700, 0.715, 0.708].map(|rate| result(CUDA, "x", rate));
    assert_eq!(
        tolerant().adjudicate(&receipts, true),
        verified(&[0, 1, 2], &[])
    );
}
