//! Tests for result comparison and adjudication.

use std::collections::BTreeMap;

use hearth_core::{
    AuditMethod, Identity, Score, ShardReceipt, ShardStatus, ShardVerifier, Verdict,
};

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

fn verifier(audit: AuditMethod) -> ShardVerifier {
    ShardVerifier::new(vec![CUDA.to_string(), MLX.to_string()], audit)
}

fn verified(agreeing: &[usize], outvoted: &[usize]) -> Verdict {
    Verdict::Verified {
        agreeing: agreeing.to_vec(),
        outvoted: outvoted.to_vec(),
        audited: agreeing.len() > 1,
    }
}

#[test]
fn a_rerun_requires_the_same_runtime_and_output() {
    let rerun = verifier(AuditMethod::Rerun);
    let primary = result(CUDA, "a", 0.5);
    assert!(rerun.agree(&primary, &result(CUDA, "a", 0.5)));
    assert!(!rerun.agree(&primary, &result(CUDA, "b", 0.5)));
    assert!(!rerun.agree(&primary, &result(MLX, "a", 0.5)));
}

#[test]
fn undeclared_runtimes_are_inadmissible() {
    let verifier = verifier(AuditMethod::Rerun);
    let undeclared = result("other@sha256:x", "a", 0.5);
    assert_eq!(verifier.verify(&undeclared, None), ShardStatus::Rejected);
    let declared = result(CUDA, "a", 0.5);
    assert_eq!(verifier.verify(&declared, None), ShardStatus::Verified);
}

#[test]
fn adjudication_follows_the_majority() {
    let rerun = verifier(AuditMethod::Rerun);
    let [a, b, c] = ["a", "b", "c"].map(|output| result(CUDA, output, 0.5));

    let judge = |receipts: &[&ShardReceipt], audited| {
        let receipts: Vec<_> = receipts.iter().map(|&receipt| receipt.clone()).collect();
        rerun.adjudicate(&receipts, audited)
    };
    assert_eq!(judge(&[&a], false), verified(&[0], &[]));
    assert_eq!(judge(&[&a], true), Verdict::NeedsAudit);
    assert_eq!(judge(&[&a, &a], true), verified(&[0, 1], &[]));
    assert_eq!(judge(&[&a, &b], true), Verdict::NeedsTieBreak);
    assert_eq!(judge(&[&a, &b, &a], true), verified(&[0, 2], &[1]));
    assert_eq!(judge(&[&a, &b, &b], true), verified(&[1, 2], &[0]));
    assert_eq!(judge(&[&a, &b, &c], true), Verdict::Unresolved);
}

// ---- Audits by likelihood (RFC-0006 §3) ------------------------------------

/// Scores that fit the model, and that do not.
const HONEST: [[f64; 2]; 3] = [[-4.0, 0.0], [1.0, -0.5], [-2.0, 0.2]];
const INVENTED: [[f64; 2]; 3] = [[24.0, 0.0], [9.0, 0.0], [13.0, 0.0]];
const COPIED: [[f64; 2]; 3] = [[-4.0, 0.0], [1.0, 11.0], [-2.0, 12.0]];

fn scored(scores: &[[f64; 2]]) -> ShardReceipt {
    let mut receipt = result(MLX, "text", 0.5);
    receipt.scores = scores.iter().copied().map(Score::from).collect();
    receipt
}

/// Judge a text that was scored like this.
fn judge_scores(scores: &[&[[f64; 2]]], audited: bool) -> Verdict {
    let mut receipts = vec![result(CUDA, "text", 0.5)];
    receipts.extend(scores.iter().map(|scores| scored(scores)));
    verifier(AuditMethod::Likelihood).adjudicate(&receipts, audited)
}

fn accepted(agreeing: &[usize], outvoted: &[usize], audited: bool) -> Verdict {
    Verdict::Verified {
        agreeing: agreeing.to_vec(),
        outvoted: outvoted.to_vec(),
        audited,
    }
}

fn refuted(agreeing: &[usize], outvoted: &[usize]) -> Verdict {
    Verdict::Refuted {
        agreeing: agreeing.to_vec(),
        outvoted: outvoted.to_vec(),
    }
}

#[test]
fn two_scorers_decide_about_a_text() {
    assert_eq!(judge_scores(&[], false), accepted(&[0], &[], false));
    assert_eq!(judge_scores(&[], true), Verdict::NeedsAudit);
    assert_eq!(judge_scores(&[&HONEST], true), Verdict::NeedsAudit);
    let twice = judge_scores(&[&HONEST, &HONEST], true);
    assert_eq!(twice, accepted(&[0, 1, 2], &[], true));
    for bad in [&INVENTED, &COPIED] {
        let twice = judge_scores(&[bad, bad], true);
        assert_eq!(twice, refuted(&[1, 2], &[0]));
    }
}

#[test]
fn a_scorer_who_makes_up_numbers_is_outvoted() {
    // The text is honest, and the numbers would fit as well.
    let lazy = [[-3.0, 0.0]; 3];
    // Most texts have nothing in common with others, which is easy to guess.
    let half_right = HONEST.map(|[temperature, _]| [temperature, 0.0]);
    for wrong in [&lazy, &half_right] {
        assert_eq!(
            judge_scores(&[wrong, &HONEST], true),
            Verdict::NeedsTieBreak
        );
    }
    assert_eq!(
        judge_scores(&[&lazy, &HONEST, &HONEST], true),
        accepted(&[0, 2, 3], &[1], true)
    );
    // The text is invented, and the scorer covers for it.
    assert_eq!(
        judge_scores(&[&INVENTED, &HONEST, &INVENTED], true),
        refuted(&[1, 3], &[0, 2])
    );
    assert_eq!(
        judge_scores(&[&INVENTED, &HONEST, &lazy], true),
        Verdict::Unresolved
    );
}

#[test]
fn a_single_score_cannot_blame_anyone() {
    assert_eq!(
        judge_scores(&[&HONEST], false),
        accepted(&[0, 1], &[], false)
    );
    assert_eq!(judge_scores(&[&INVENTED], false), Verdict::Unresolved);
}

#[test]
fn scores_of_another_text_say_nothing() {
    let by_likelihood = verifier(AuditMethod::Likelihood);
    let mut other = scored(&HONEST);
    other.output_sha256 = "other".to_string();
    assert!(by_likelihood.agree(&scored(&HONEST), &scored(&HONEST)));
    assert!(!by_likelihood.agree(&scored(&HONEST), &other));

    let primary = result(CUDA, "text", 0.5);
    let verify = |audit: &ShardReceipt| by_likelihood.verify(&primary, Some(audit));
    assert_eq!(verify(&scored(&HONEST)), ShardStatus::Verified);
    assert_eq!(verify(&scored(&INVENTED)), ShardStatus::Disputed);
    assert_eq!(verify(&other), ShardStatus::Disputed);
}

#[test]
fn any_runtime_may_score_but_silence_is_no_score() {
    let (rerun, by_likelihood) = (
        verifier(AuditMethod::Rerun),
        verifier(AuditMethod::Likelihood),
    );
    assert!(rerun.requires_same_runtime());
    assert!(!by_likelihood.requires_same_runtime());

    let silent = scored(&[]);
    assert!(rerun.is_admissible_audit(&silent));
    assert!(!by_likelihood.is_admissible_audit(&silent));
    assert!(by_likelihood.is_admissible_audit(&scored(&INVENTED)));
}

#[test]
fn doubt_about_the_limit_favors_the_writer() {
    // Both scorers are within a hair of each other, on both sides of the limit.
    let (below, above) = ([[17.9, 0.0]], [[18.05, 0.0]]);
    assert_eq!(
        judge_scores(&[&above, &above], true),
        refuted(&[1, 2], &[0])
    );
    let split = judge_scores(&[&above, &below], true);
    assert_eq!(split, accepted(&[0, 1, 2], &[], true));
}
