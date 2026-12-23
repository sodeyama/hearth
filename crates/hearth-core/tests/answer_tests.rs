//! What `hearth.verifiers.numeric_answer_v1` accepts. These tables are part of
//! its definition: if one has to change, the verifier needs a new name.

use hearth_core::{Completion, FinishReason, VerifierName, VerifierSpec};
use serde_json::{Value, json};

fn verifier() -> VerifierSpec {
    VerifierSpec {
        name: VerifierName::NumericAnswerV1,
        answer_field: "answer".to_string(),
    }
}

fn expected(answer: &Value) -> Option<f64> {
    verifier()
        .expected_answer(&json!({ "answer": answer }))
        .ok()
}

fn passes_with(text: &str, finish_reason: FinishReason, answer: &Value) -> bool {
    let completion = Completion {
        text: text.to_string(),
        tokens: None,
        finish_reason,
    };
    verifier().passes(&completion, expected(answer).unwrap())
}

fn passes(text: &str, answer: impl Into<Value>) -> bool {
    passes_with(text, FinishReason::Stop, &answer.into())
}

#[test]
fn numbers_are_read_as_people_and_models_write_them() {
    for (text, answer) in [
        ("42", 42.0),
        ("The answer is 42.", 42.0),
        ("**42**", 42.0),
        ("It costs $1,234.50.", 1234.5),
        ("\\(1{,}234{,}567\\) cups", 1_234_567.0),
        ("\\[ 12\\,500 \\]", 12_500.0),
        ("She is left with -$5", -5.0),
        ("She is left with $-5", -5.0),
        ("She is left with \u{2212}5", -5.0),
        ("x=-5", -5.0),
        ("10-5", 5.0),
        ("f(a)-5", 5.0),
        ("a ratio of .5", 0.5),
        ("1.5e3 meters", 1500.0),
        ("1.5E-3", 0.0015),
        ("50%", 50.0),
        ("$\\mathbf{42}$", 42.0),
        ("50 m^2", 50.0),
        ("50 \\text{ m}^{2}", 50.0),
        ("50 with x2 and y_1", 50.0),
        ("0", 0.0),
        ("1, 2, 3", 3.0),
        ("12,3456", 3456.0),
    ] {
        assert!(passes(text, answer), "{text}");
        assert!(!passes(text, answer + 1.0), "{text}");
    }
}

#[test]
fn a_marked_answer_wins_over_other_numbers() {
    for (text, answer) in [
        ("\\boxed{42} is the result of 6 * 7", 42.0),
        ("\\boxed{41}. No: \\boxed{42}, since 6 * 7", 42.0),
        ("so\n#### 42\nin 3 steps", 42.0),
        ("#### 41\n\\boxed{42} 7", 42.0),
        ("\\boxed{41}\n#### 42\n7", 42.0),
        ("#### \\boxed{42} 7", 42.0),
        ("#### $1,234.\n7", 1234.0),
        ("\\boxed{42 \\text{ dollars}} 7", 42.0),
        ("\\boxed{\\text{42 eggs per tray}} 7", 42.0),
        ("\\boxed{18000 \\, \\text{km}} 7", 18000.0),
        ("\\boxed{x = -\\$1\\,234.5} 7", -1234.5),
        ("\\boxed{1,\\!234} 7", 1234.0),
        ("\\boxed{0.5\\%} 7", 0.5),
        ("\\boxed{\\mathbf{42}} 7", 42.0),
    ] {
        assert!(passes(text, answer), "{text}");
        assert!(!passes(text, 7.0), "{text}");
    }
}

#[test]
fn headings_are_not_answers() {
    for text in [
        "#### Step 7: add\nThe answer is 42.",
        "#### 7. Add the numbers\nThe answer is 42.",
        "#### 7 + 3\nThe answer is 42.",
    ] {
        assert!(passes(text, 42.0), "{text}");
        assert!(!passes(text, 7.0), "{text}");
    }
}

#[test]
fn an_ambiguous_box_has_no_answer() {
    for text in [
        "\\boxed{\\frac{1}{2}}",
        "\\boxed{2^{3}}",
        "\\boxed{2^n}",
        "\\boxed{2_n}",
        "\\boxed{\\sqrt{2}}",
        "\\boxed{2\\pi}",
        "\\boxed{1 \\text{ or } 2}",
        "\\boxed{1, 2}",
        "\\boxed{3 \\times 2}",
        "\\boxed{x-2}",
        "\\boxed{2x + y}",
        "\\boxed{}",
        "\\boxed{two}",
        // Cut off or never closed.
        "\\boxed{2",
        "\\boxed{2 \\text{ km}",
    ] {
        for answer in [0.0, 0.5, 1.0, 2.0, 3.0, 8.0] {
            assert!(!passes(text, answer), "{text} as {answer}");
        }
        // Even if a number elsewhere would be right.
        assert!(!passes(&format!("\\boxed{{2}} {text} 2"), 2.0), "{text}");
    }
}

#[test]
fn listing_many_numbers_does_not_help() {
    let all: Vec<String> = (0..1000).map(|n| n.to_string()).collect();
    let boxes: Vec<String> = all.iter().map(|n| format!("\\boxed{{{n}}}")).collect();
    for text in [all.join(" "), boxes.join(" ")] {
        assert!(passes(&text, 999.0));
        assert!((0..999).all(|n| !passes(&text, f64::from(n))));
    }
}

#[test]
fn a_text_that_was_cut_off_needs_a_marked_answer() {
    let cut = |text| passes_with(text, FinishReason::Length, &json!(42));
    assert!(passes("First, 6 * 7 = 42", 42.0));
    assert!(!cut("First, 6 * 7 = 42"));
    assert!(cut("\\boxed{42} because"));
    assert!(cut("#### 42\nbecause"));
}

#[test]
fn text_without_a_number_fails() {
    for text in ["", "I do not know.", "x2", "...", "$", "-", "\u{0665}"] {
        assert!(!passes(text, 0.0), "{text}");
        assert!(!passes(text, 2.0), "{text}");
    }
}

#[test]
fn fractions_may_be_rounded_but_not_guessed() {
    for (text, answer, right) in [
        ("14053029.67", 14_053_029.666_666_666, true),
        ("14053029.6667", 14_053_029.666_666_666, true),
        (
            "14053029.666666666666666666666",
            14_053_029.666_666_666,
            true,
        ),
        ("14053029.66", 14_053_029.666_666_666, false),
        ("14053029.7", 14_053_029.666_666_666, false),
        ("14053030", 14_053_029.666_666_666, false),
        // The dataset meant 3244047.1.
        ("3244047.1", 3_244_047.099_999_999_6, true),
        ("3244047.0999999996", 3_244_047.099_999_999_6, true),
        ("153957440", 153_957_439.999_999_97, true),
        ("2.68", 2.675, true),
        ("0.33", 1.0 / 3.0, true),
        ("0.3", 1.0 / 3.0, false),
        ("0.0017", 0.001_679_164_8, true),
        ("0.002", 0.001_679_164_8, false),
        ("0.00", 0.001_679_164_8, false),
        ("0.00", 0.0, true),
        ("42.00", 42.0, true),
        ("42.001", 42.0, false),
        ("41.99", 42.0, false),
        ("1e400", 1e300, false),
        ("1e-99999999999", 0.0, true),
        ("1e99999999999", 1e300, false),
    ] {
        assert_eq!(passes(text, answer), right, "{text} for {answer}");
    }
}

#[test]
fn an_expected_answer_must_be_unambiguous() {
    for (answer, value) in [
        (json!(-9_867_630.0), Some(-9_867_630.0)),
        (json!(18), Some(18.0)),
        (json!("18"), Some(18.0)),
        (json!(" $1,234.50 "), Some(1234.5)),
        (json!("She has 3 * 6 = 18 eggs.\n#### 18"), Some(18.0)),
        (json!("Thus $x = \\boxed{18}$."), Some(18.0)),
        (json!("She has 18 eggs"), None),
        (json!("\\frac{1}{2}"), None),
        (json!("1/2"), None),
        (json!("\\boxed{\\frac{1}{2}}"), None),
        (json!(""), None),
        (json!(null), None),
        (json!(true), None),
        (json!([18]), None),
        (json!("1e999"), None),
    ] {
        assert_eq!(expected(&answer), value, "{answer}");
    }
    for item in [json!({ "other": 18 }), json!(18)] {
        let err = verifier().expected_answer(&item).unwrap_err();
        assert_eq!(err.to_string(), "no readable answer in 'answer'");
    }
}

#[test]
fn long_and_odd_texts_are_read_in_linear_time() {
    let started = std::time::Instant::now();
    for unit in [
        "1",
        "1,234",
        ",",
        ".5",
        "-",
        "$",
        "{",
        "\\boxed{",
        "#### 1 a\n",
        "####\n",
        "1e",
        "−é",
    ] {
        let _ = passes(&unit.repeat(200_000 / unit.len()), 1.0);
    }
    // This takes a fraction of a second, and minutes if every box is scanned to
    // the end. The limit leaves room for a busy machine.
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}
