//! Shard outputs, and the attempts to forge one (RFC-0004 §3).

use std::collections::BTreeMap;

use hearth_core::{
    Completion, FinishReason, OutputError, PASS_RATE, ShardEncoder, VerifierName, VerifierSpec,
};

const ANSWERS: [f64; 2] = [18.0, 3.0];

fn verifier() -> VerifierSpec {
    VerifierSpec {
        name: VerifierName::NumericAnswerV1,
        answer_field: "answer".to_string(),
    }
}

/// Items 7 and 8 with two rollouts each.
fn encoder(verifier: Option<&VerifierSpec>) -> ShardEncoder<'_> {
    ShardEncoder {
        items: 7..9,
        rollouts_per_prompt: 2,
        verifier: verifier.map(|verifier| (verifier, ANSWERS.as_slice())),
    }
}

fn completions(texts: &[&str]) -> Vec<Completion> {
    let completion = |text: &&str| Completion {
        text: (*text).to_string(),
        tokens: None,
        finish_reason: FinishReason::Stop,
    };
    texts.iter().map(completion).collect()
}

const TEXTS: [&str; 4] = ["It is 18.", "It is 17.\n", "\"3\"", "18"];

const LABELED: &str = r#"{"item":7,"rollout":0,"text":"It is 18.","finish_reason":"stop","passed":true}
{"item":7,"rollout":1,"text":"It is 17.\n","finish_reason":"stop","passed":false}
{"item":8,"rollout":0,"text":"\"3\"","finish_reason":"stop","passed":true}
{"item":8,"rollout":1,"text":"18","finish_reason":"stop","passed":false}
"#;

#[test]
fn completions_are_numbered_and_labeled() {
    let verifier = verifier();
    let labeled = encoder(Some(&verifier)).encode(&completions(&TEXTS));
    let labeled = labeled.unwrap();
    assert_eq!(String::from_utf8(labeled.bytes).unwrap(), LABELED);
    assert_eq!(
        labeled.metrics,
        BTreeMap::from([(PASS_RATE.to_string(), 0.5)])
    );

    let plain = encoder(None).encode(&completions(&TEXTS)).unwrap();
    let unlabeled = LABELED
        .replace(r#","passed":true"#, "")
        .replace(r#","passed":false"#, "");
    assert_eq!(String::from_utf8(plain.bytes).unwrap(), unlabeled);
    assert!(plain.metrics.is_empty());
}

#[test]
fn every_completion_has_to_be_there() {
    for count in [0, 1, 3, 5] {
        let texts = vec!["18"; count];
        assert_eq!(
            encoder(None).encode(&completions(&texts)),
            Err(OutputError::Count {
                actual: count,
                expected: 4
            })
        );
    }
}

#[test]
fn a_saved_draw_uses_the_accepted_output_without_answer_labels() {
    let rule = verifier();
    for verifier in [None, Some(&rule)] {
        let mut output = encoder(verifier).encode(&completions(&TEXTS)).unwrap();
        assert!(output.allows_audit_sample(64, &[0, 1, 2, 3]));
        for sample in [
            &[][..],
            &[0, 1, 2],
            &[0, 1, 1, 3],
            &[0, 2, 1, 3],
            &[0, 1, 2, 4],
        ] {
            assert!(!output.allows_audit_sample(64, sample));
        }
        output.bytes[0] = b'?';
        assert!(!output.allows_audit_sample(64, &[0, 1, 2, 3]));
    }
}

#[test]
fn a_saved_draw_respects_the_token_budget_of_the_original_completions() {
    let encoder = ShardEncoder {
        items: 0..33,
        rollouts_per_prompt: 1,
        verifier: None,
    };
    let text = "x".repeat(32_768);
    let mut answers = completions(&[text.as_str(); 33]);
    let all: Vec<_> = (0..33).collect();
    let first = &all[..32];
    let output = encoder.encode(&answers).unwrap();
    assert!(output.allows_audit_sample(32_768, first));
    assert!(!output.allows_audit_sample(32_768, &all));
    assert!(!output.allows_audit_sample(32_767, first));
    assert!(output.allows_audit_sample(32_767, &all));
    answers[0].tokens = Some(vec![1]);
    let output = encoder.encode(&answers).unwrap();
    assert!(!output.allows_audit_sample(32_768, first));
    assert!(output.allows_audit_sample(32_768, &all));
}

#[test]
fn an_honest_output_passes_the_check() {
    let verifier = verifier();
    let encoder = encoder(Some(&verifier));
    let (found, metrics) = encoder.check(LABELED.as_bytes()).unwrap();
    assert_eq!(found, completions(&TEXTS));
    assert_eq!(metrics[PASS_RATE], 0.5);
}

#[test]
fn a_forged_output_fails_the_check() {
    let verifier = verifier();
    let encoder = encoder(Some(&verifier));
    let line = |line| OutputError::Line { line };
    let forgeries = [
        // A label that its text does not earn, in either direction.
        (LABELED.replace("false", "true"), line(2)),
        (LABELED.replace("true", "false"), line(1)),
        // No labels at all.
        (LABELED.replace(r#","passed":true"#, ""), line(1)),
        // Something for a careless reader of the published file.
        (LABELED.replace("\"passed\"", "\"score\""), line(1)),
        (LABELED.replace("true}", "true,\"passed\":true}"), line(1)),
        (LABELED.replace("{\"item\"", "{ \"item\""), line(1)),
        (LABELED.replace("It is 18", "It\\u0020is 18"), line(1)),
        (LABELED.replace("\n{", "\r\n{"), line(1)),
        (LABELED.trim_end().to_string(), line(4)),
        (
            LABELED.replace("}\n{\"item\":8", "}\n\n{\"item\":8"),
            line(3),
        ),
        // Another item's or rollout's place.
        (LABELED.replace("\"item\":8", "\"item\":9"), line(3)),
        (LABELED.replace("\"rollout\":1", "\"rollout\":0"), line(2)),
        (LABELED.replace("\"stop\"", "\"other\""), line(1)),
    ];
    for (forgery, error) in forgeries {
        assert_ne!(forgery, LABELED);
        assert_eq!(encoder.check(forgery.as_bytes()), Err(error), "{forgery}");
    }

    let first: String = LABELED.split_inclusive('\n').take(3).collect();
    for (output, actual) in [(String::new(), 0), (first, 3), (LABELED.repeat(2), 8)] {
        let error = OutputError::Count {
            actual,
            expected: 4,
        };
        assert_eq!(encoder.check(output.as_bytes()), Err(error));
    }
    assert_eq!(encoder.check(b"\xff\n"), Err(line(1)));
}

/// The broker has no tokenizer. It only sees to it that whoever reads the published
/// file finds tokens where they belong, and nothing else.
#[test]
fn a_line_may_name_the_tokens_of_its_text() {
    let mut completions = completions(&TEXTS);
    completions[1].tokens = Some(vec![2132, 374, 220, 4_294_967_295]);
    completions[2].tokens = Some(vec![]);
    let output = encoder(None).encode(&completions).unwrap();
    let text = String::from_utf8(output.bytes).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(
        lines[1],
        r#"{"item":7,"rollout":1,"text":"It is 17.\n","tokens":[2132,374,220,4294967295],"finish_reason":"stop"}"#
    );
    assert!(lines[2].contains(r#","tokens":[],"#), "{}", lines[2]);
    assert!(!lines[0].contains("tokens") && !lines[3].contains("tokens"));
    let (found, _) = encoder(None).check(text.as_bytes()).unwrap();
    assert_eq!(found, completions);

    for tokens in [
        "null",
        "[2132, 374]",
        "[-1]",
        "[2132.0]",
        "[4294967296]",
        "[02132]",
        "\"2132\"",
        "[2132],\"tokens\":[2132]",
    ] {
        let forged = text.replace("[2132,374,220,4294967295]", tokens);
        assert_ne!(forged, text);
        assert_eq!(
            encoder(None).check(forged.as_bytes()),
            Err(OutputError::Line { line: 2 }),
            "{tokens}"
        );
    }
}
