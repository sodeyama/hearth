//! Shard outputs (RFC-0003 §4).

use hearth_core::{Completion, FinishReason, OutputError, ShardEncoder};

/// Items 7 and 8 with two rollouts each.
fn encoder() -> ShardEncoder {
    ShardEncoder {
        items: 7..9,
        rollouts_per_prompt: 2,
    }
}

fn completions(texts: &[&str]) -> Vec<Completion> {
    let completion = |text: &&str| Completion {
        text: (*text).to_string(),
        finish_reason: FinishReason::Stop,
    };
    texts.iter().map(completion).collect()
}

const TEXTS: [&str; 4] = ["It is 18.", "It is 17.\n", "\"3\"", "18"];

const NUMBERED: &str = r#"{"item":7,"rollout":0,"text":"It is 18.","finish_reason":"stop"}
{"item":7,"rollout":1,"text":"It is 17.\n","finish_reason":"stop"}
{"item":8,"rollout":0,"text":"\"3\"","finish_reason":"stop"}
{"item":8,"rollout":1,"text":"18","finish_reason":"stop"}
"#;

#[test]
fn completions_are_numbered() {
    let output = encoder().encode(completions(&TEXTS)).unwrap();
    assert_eq!(String::from_utf8(output.bytes).unwrap(), NUMBERED);
    assert!(output.metrics.is_empty());
}

#[test]
fn every_completion_has_to_be_there() {
    for count in [0, 1, 3, 5] {
        let texts = vec!["18"; count];
        assert_eq!(
            encoder().encode(completions(&texts)),
            Err(OutputError::Count {
                actual: count,
                expected: 4
            })
        );
    }
}
