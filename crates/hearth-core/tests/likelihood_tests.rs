//! Rules of RFC-0006 §2 for telling who wrote a text.

use hearth_core::{
    Completion, FinishReason, GenerationParams, Likelihood, MIN_MAX_TOKENS, fits_model, score,
    scores_agree, scoring_temperature,
};

fn params(temperature: f64) -> GenerationParams {
    GenerationParams {
        temperature,
        max_tokens: 100,
        ..GenerationParams::default()
    }
}

fn completion(finish_reason: FinishReason) -> Completion {
    Completion {
        text: String::new(),
        finish_reason,
    }
}

fn found(tokens: u32, hotter: f64, colder: f64) -> Likelihood {
    Likelihood {
        tokens,
        hotter,
        colder,
    }
}

fn stopped(hotter: f64, colder: f64) -> f64 {
    let text = completion(FinishReason::Stop);
    score(&found(50, hotter, colder), &text, &params(0.8))
}

#[test]
fn a_score_is_the_logarithm_of_the_mean_ratio() {
    let expected = f64::midpoint(2.0_f64.exp(), (-1.0_f64).exp()).ln();
    assert!((stopped(2.0, -1.0) - expected).abs() < 1e-12);
    assert!((stopped(-1.0, 2.0) - expected).abs() < 1e-12);
    // Neither side overflows or vanishes, however long the text is.
    assert!((stopped(5_000.0, -9_000.0) - (5_000.0 - 2.0_f64.ln())).abs() < 1e-9);
    assert!((stopped(-5_000.0, -5_000.0) + 5_000.0).abs() < 1e-9);
}

/// A model with few tokens, for which every text can be tried.
#[test]
fn the_mean_ratio_of_honest_texts_is_one() {
    let probabilities = |temperature: f64, step: usize| {
        let logits = [[0.0, 1.0, 3.0], [2.0, 2.0, -1.0], [0.5, 0.0, 0.0]][step];
        let weights = logits.map(|logit: f64| (logit / temperature).exp());
        let sum: f64 = weights.iter().sum();
        weights.map(|weight| weight / sum)
    };
    let likelihood = |temperature: f64, text: usize| -> f64 {
        (0..3)
            .map(|step| probabilities(temperature, step)[text / 3_usize.pow(step as u32) % 3])
            .product()
    };
    let mean: f64 = (0..27)
        .map(|text| {
            let honest = likelihood(0.8, text);
            let ratio = |temperature| (likelihood(temperature, text) / honest).ln();
            honest * stopped(ratio(0.8 * 4.0 / 3.0), ratio(0.8 * 4.0 / 5.0)).exp()
        })
        .sum();
    assert!((mean - 1.0).abs() < 1e-12, "{mean}");
}

#[test]
fn greedy_text_is_not_blamed_for_being_likely() {
    let text = completion(FinishReason::Stop);
    assert_eq!(scoring_temperature(&params(0.0)), 0.2);
    assert_eq!(scoring_temperature(&params(0.8)), 0.8);
    let likely = found(50, -3.0, 40.0);
    assert_eq!(score(&likely, &text, &params(0.0)), -3.0);
    assert!(score(&likely, &text, &params(0.2)) > 39.0);
}

#[test]
fn a_text_cannot_blame_the_limit_for_ending_early() {
    let judge = |tokens, reason| {
        score(
            &found(tokens, -9.0, -9.0),
            &completion(reason),
            &params(0.8),
        )
    };
    // Splitting the text into tokens again may give a few more or fewer.
    for tokens in [86, 100, 114] {
        assert!(judge(tokens, FinishReason::Length) < 0.0, "{tokens}");
    }
    for tokens in [0, 85, 115, u32::MAX] {
        assert!(!fits_model(&[judge(tokens, FinishReason::Length)]));
    }
    assert!(judge(0, FinishReason::Stop) < 0.0);
    assert!(judge(115, FinishReason::Stop) > 100.0);
}

#[test]
fn a_few_invented_texts_stand_out_from_many_honest_ones() {
    let shard = |invented: &[f64]| {
        let mut scores = vec![-4.0; 132];
        scores[..invented.len()].copy_from_slice(invented);
        fits_model(&scores)
    };
    assert!(shard(&[]));
    // Measured: single honest completions reach about 2.
    assert!(shard(&[2.0; 13]));
    assert!(!shard(&[13.0; 4]));
    assert!(!shard(&[24.0]));
    assert!(!shard(&[1_000.0]));
    // Many slightly odd ones add up.
    assert!(!fits_model(&[3.0; 132]));
    assert!(fits_model(&[0.0; 10_000]));
}

#[test]
fn the_limit_is_one_in_a_million() {
    // A single completion counts 1/32.
    let limit = (1e6 * 32.0_f64 - 31.0).ln();
    assert!(fits_model(&[limit - 1e-6]));
    assert!(!fits_model(&[limit + 1e-6]));
}

/// Whoever hands in nothing says that the limit cut it off.
#[test]
fn nothing_is_too_short_for_any_limit_that_a_job_may_have() {
    let nothing = |max_tokens: u32| {
        let limited = GenerationParams {
            max_tokens,
            ..params(0.8)
        };
        let text = completion(FinishReason::Length);
        fits_model(&[score(&found(0, 0.0, 0.0), &text, &limited); 100])
    };
    assert!((MIN_MAX_TOKENS..5_000).all(|limit| !nothing(limit)));
    assert!(nothing(4), "a shorter limit would let it pass");
}

#[test]
fn two_scorers_agree_only_if_every_score_does() {
    let scores = [-4.0, 1.5, 200.0];
    assert!(scores_agree(&scores, &[-4.04, 1.46, 201.9]));
    assert!(!scores_agree(&scores, &[-4.0, 1.56, 200.0]));
    assert!(!scores_agree(&scores, &[-4.0, 1.5, 202.1]));
    assert!(!scores_agree(&scores, &scores[..2]));
    assert!(!scores_agree(&[f64::NAN], &[f64::NAN]));
}
