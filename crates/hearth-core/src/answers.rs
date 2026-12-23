//! Reads the final answer of a completion and compares it with the expected
//! one (RFC-0004 §4).
//!
//! What this module accepts is frozen under the name
//! `hearth.verifiers.numeric_answer_v1`. Published labels depend on it, so any
//! change in behavior needs a new name.

use serde_json::Value;
use thiserror::Error;

use crate::completions::{Completion, FinishReason};
use crate::models::{VerifierName, VerifierSpec};

const BOX: &str = "\\boxed{";
const RULE: &str = "####";
const CURRENCY: [char; 4] = ['$', '€', '£', '¥'];

/// A dataset item does not say what the right answer is.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("no readable answer in '{0}'")]
pub struct UnreadableAnswer(String);

/// A number as it is written in a text.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Number {
    /// Rounded to 15 significant digits, which hides the noise that binary
    /// floating point adds to decimal fractions.
    value: f64,
    /// Digits shown after the decimal point.
    decimals: i32,
    /// Digits shown from the first one that is not zero.
    significant: usize,
}

impl VerifierSpec {
    /// The answer that a dataset item expects.
    pub fn expected_answer(&self, item: &Value) -> Result<f64, UnreadableAnswer> {
        let VerifierName::NumericAnswerV1 = self.name;
        let answer = match item.get(&self.answer_field) {
            Some(Value::Number(number)) => number.as_f64().map(round),
            // Nothing is guessed here: the text is a number or marks one.
            Some(Value::String(text)) => marked_answer(text)
                .unwrap_or_else(|| bare(text))
                .map(|number| number.value),
            _ => None,
        };
        answer
            .filter(|answer| answer.is_finite())
            .ok_or_else(|| UnreadableAnswer(self.answer_field.clone()))
    }

    /// Whether a completion arrives at the expected answer.
    #[must_use]
    pub fn passes(&self, completion: &Completion, expected: f64) -> bool {
        let VerifierName::NumericAnswerV1 = self.name;
        let answer = match (marked_answer(&completion.text), completion.finish_reason) {
            (Some(marked), _) => marked,
            (None, FinishReason::Stop) => last_number(&completion.text),
            // The last number of a text that was cut off is not its answer.
            (None, FinishReason::Length) => None,
        };
        answer.is_some_and(|answer| agrees(answer, expected))
    }
}

/// Equal, or the expected value rounded to the decimals that are shown.
fn agrees(answer: Number, expected: f64) -> bool {
    if answer.value == expected {
        return true;
    }
    if answer.decimals < 2 || answer.significant < 2 {
        return false;
    }
    // Parsed, because the result of `powi` may differ between platforms.
    let half_a_unit: f64 = format!("5e-{}", answer.decimals.saturating_add(1))
        .parse()
        .expect("a valid number");
    let rounding_error = expected.abs() * 4.0 * f64::EPSILON;
    (answer.value - expected).abs() <= half_a_unit + rounding_error
}

/// The last `\boxed{…}` or `#### …`, whichever comes later. `Some(None)` means
/// that an answer is marked but is not a single number.
fn marked_answer(text: &str) -> Option<Option<Number>> {
    let boxed = text.rfind(BOX);
    let mut end = text.len();
    for line in text.rsplit('\n') {
        let start = end - line.len();
        if boxed.is_some_and(|boxed| boxed >= start) {
            break;
        }
        // Models also write headings with four hashes.
        if let Some(number) = line.trim_start().strip_prefix(RULE).and_then(bare) {
            return Some(Some(number));
        }
        end = start.saturating_sub(1);
    }
    boxed.map(|start| in_box(&text[start + BOX.len()..]))
}

/// The number in a box, whose content may add a unit or a variable name but no
/// arithmetic.
fn in_box(rest: &str) -> Option<Number> {
    let mut depth = 1;
    let end = rest.bytes().position(|byte| {
        match byte {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        depth == 0
    })?;
    let content = strip_text_commands(&rest[..end]);
    sole_number(&content, |c| {
        c.is_alphabetic() || c.is_whitespace() || CURRENCY.contains(&c) || "%=.,:".contains(c)
    })
}

/// Remove the LaTeX commands that only change how something looks.
fn strip_text_commands(content: &str) -> String {
    let mut content = content.to_string();
    for command in ["\\text{", "\\textbf{", "\\mathrm{", "\\mathbf{"] {
        content = content.replace(command, " {");
    }
    for (command, plain) in [
        ("\\,", ","),
        ("\\!", ""),
        ("\\;", " "),
        ("\\ ", " "),
        ("~", " "),
        ("\\$", "$"),
        ("\\%", "%"),
    ] {
        content = content.replace(command, plain);
    }
    content
}

/// The number in a text that contains nothing else of substance.
fn bare(text: &str) -> Option<Number> {
    let text = text.trim().trim_matches('*').replace("\\$", "$");
    let text = text.strip_suffix('.').unwrap_or(&text);
    sole_number(text, |c| {
        c.is_whitespace() || CURRENCY.contains(&c) || c == '%'
    })
}

/// The only number in `text`, if everything around it is `allowed`.
fn sole_number(text: &str, allowed: impl Fn(char) -> bool) -> Option<Number> {
    let digit = text.find(|c: char| c.is_ascii_digit())?;
    let start = start_of_number(text, digit);
    let (number, end) = number_at(text, start)?;
    let before = before_sign(&text[..start]).unwrap_or(&text[..start]);
    let braces = |c| c == '{' || c == '}';
    let harmless = |part: &str| part.chars().all(|c| allowed(c) || braces(c));
    (harmless(before) && harmless(&text[end..])).then_some(number)
}

/// The last number in running text. Digits that belong to a name (`x2`) or an
/// exponent (`m^2`) do not count.
fn last_number(text: &str) -> Option<Number> {
    let mut last = None;
    let mut position = 0;
    while let Some(offset) = text[position..].find(|c: char| c.is_ascii_digit()) {
        let start = start_of_number(text, position + offset);
        let (number, end) = number_at(text, start)?;
        let before = &text[..start];
        let attached = before.ends_with(|c: char| c.is_alphabetic() || c == '_' || c == '^');
        if !attached && !before.ends_with("^{") && !before.ends_with("_{") {
            last = Some(number);
        }
        position = end;
    }
    last
}

/// Include the decimal point of a number such as `.5`, but not a full stop.
fn start_of_number(text: &str, digit: usize) -> usize {
    match text[..digit].strip_suffix('.') {
        Some(before) if !before.ends_with(|c: char| c.is_alphanumeric() || c == '.') => digit - 1,
        _ => digit,
    }
}

/// Read the number whose first digit or decimal point is at `start`, and return
/// it with the position after it. The sign is taken from the text before.
fn number_at(text: &str, start: usize) -> Option<(Number, usize)> {
    let bytes = text.as_bytes();
    let digits_from = |position: usize| {
        let rest = &bytes[position.min(bytes.len())..];
        rest.iter().take_while(|byte| byte.is_ascii_digit()).count()
    };

    let mut end = start + digits_from(start);
    let mut written = text[start..end].to_string();
    if (1..=3).contains(&written.len()) {
        while let Some(group) = ["{,}", ",\\!", "\\,", ","]
            .iter()
            .find(|separator| text[end..].starts_with(**separator))
            .map(|separator| end + separator.len())
            .filter(|&group| digits_from(group) == 3)
        {
            written.push_str(&text[group..group + 3]);
            end = group + 3;
        }
    }
    let mut decimals = 0;
    if bytes.get(end) == Some(&b'.') && digits_from(end + 1) > 0 {
        let fraction = digits_from(end + 1);
        written.push_str(&text[end..=end + fraction]);
        end += 1 + fraction;
        decimals = i32::try_from(fraction).unwrap_or(i32::MAX);
    }
    let significant = written
        .bytes()
        .filter(u8::is_ascii_digit)
        .skip_while(|&digit| digit == b'0')
        .count();
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let signed = matches!(bytes.get(end + 1), Some(b'+' | b'-'));
        let first = end + 1 + usize::from(signed);
        let last = first + digits_from(first);
        if last > first {
            // Too large for an integer means zero or infinity either way.
            let exponent = text[end + 1..last].parse().unwrap_or(0);
            written.push_str(&text[end..last]);
            decimals = decimals.saturating_sub(exponent);
            end = last;
        }
    }
    let magnitude: f64 = written.parse().ok()?;
    let negative = before_sign(&text[..start]).is_some();
    let number = Number {
        value: round(if negative { -magnitude } else { magnitude }),
        decimals,
        significant,
    };
    Some((number, end))
}

/// If the text before a number ends in a minus sign, as in `-5`, `-$5`, or
/// `$-5`, return what comes before the sign. In `10-5` and `(a)-5` the same
/// character subtracts.
fn before_sign(before: &str) -> Option<&str> {
    let unpriced = before.trim_end_matches(CURRENCY);
    let unpriced = match unpriced.strip_suffix('\\') {
        Some(escaped) if unpriced.len() < before.len() => escaped,
        _ => unpriced,
    };
    unpriced
        .strip_suffix(['-', '−'])
        .filter(|rest| !rest.ends_with(|c: char| c.is_alphanumeric() || c == ')' || c == '}'))
}

fn round(value: f64) -> f64 {
    format!("{value:.14e}").parse().expect("a valid number")
}
