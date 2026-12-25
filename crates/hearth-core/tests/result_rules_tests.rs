//! Change these examples only with the version that peers exchange.

use hearth_core::{
    Completion, FinishReason, GenerationParams, Likelihood, PASS_RATE, RESULT_RULES, ShardEncoder,
    VerifierName, VerifierSpec, scores,
};
use serde_json::json;

#[test]
fn scores_under_rules_one() {
    assert_eq!(RESULT_RULES, 1);
    let params = GenerationParams {
        temperature: 0.8,
        max_tokens: 512,
        ..GenerationParams::default()
    };
    let found = |chosen| {
        Some(Likelihood {
            chosen,
            hotter: -0.31,
            colder: 0.12,
        })
    };
    let texts = [
        found(vec![
            [0.6482435, 0.21, 0.48, 0.31],
            [0.8665042, 0.0, 0.9996, 0.0004],
        ]),
        found(vec![
            [1.0 / 16_777_216.0, 0.0, 0.1, 0.9],
            [1.0, 0.99999, 0.00001, 0.0],
            [0.9, 0.0, 0.6, 0.4],
        ]),
        None,
    ];
    let expected = [
        [-0.072063398, -0.123347987],
        [-0.072063398, 11.784959489],
        [1000.0, 0.0],
    ];
    let actual = scores(&texts, &params);
    assert_eq!(actual.len(), expected.len());
    // Machines differ a little in their logarithms and exponentials.
    for (score, [temperature, foreign]) in actual.iter().zip(expected) {
        assert!((score.temperature - temperature).abs() < 1e-6, "{score:?}");
        assert!((score.foreign - foreign).abs() < 1e-6, "{score:?}");
    }
}

#[test]
fn output_and_labels_under_rules_one() {
    assert_eq!(RESULT_RULES, 1);
    let verifier = VerifierSpec {
        name: VerifierName::NumericAnswerV1,
        answer_field: "answer".into(),
    };
    let answers = [verifier
        .expected_answer(&json!({"answer": "#### 2.675"}))
        .unwrap()];
    let encoder = ShardEncoder {
        items: 7..8,
        rollouts_per_prompt: 2,
        verifier: Some((&verifier, &answers)),
    };
    let texts = [
        Completion {
            text: "So\n#### 2.68\n3 steps".into(),
            tokens: None,
            finish_reason: FinishReason::Stop,
        },
        Completion {
            text: "2.675".into(),
            tokens: Some(vec![4, 1]),
            finish_reason: FinishReason::Length,
        },
    ];
    let bytes = br#"{"item":7,"rollout":0,"text":"So\n#### 2.68\n3 steps","finish_reason":"stop","passed":true}
{"item":7,"rollout":1,"text":"2.675","tokens":[4,1],"finish_reason":"length","passed":false}
"#;
    let output = encoder.encode(&texts).unwrap();
    assert_eq!(output.bytes, bytes);
    assert_eq!(output.metrics[PASS_RATE], 0.5);
    assert_eq!(encoder.check(bytes).unwrap().0, texts);
}
