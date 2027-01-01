//! Output of the workloads that generate text (RFC-0004 §3).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::models::VerifierSpec;

/// Metric that a verifier reports: the share of completions that pass.
pub const PASS_RATE: &str = "pass_rate";

/// Why the model stopped writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FinishReason {
    Stop,
    Length,
}

/// One answer of a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Completion {
    pub text: String,
    /// The tokens that the model chose, unless its tokenizer splits the text into
    /// just these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Vec<u32>>,
    pub finish_reason: FinishReason,
}

/// One line of a shard's output.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<'a> {
    item: u32,
    rollout: u32,
    text: Cow<'a, str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<Cow<'a, [u32]>>,
    finish_reason: FinishReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passed: Option<bool>,
}

/// Result of executing a shard.
#[derive(Debug, Clone, PartialEq)]
pub struct ShardOutput {
    pub bytes: Vec<u8>,
    pub metrics: BTreeMap<String, f64>,
}

/// Why completions are not the output of a shard.
#[derive(Debug, PartialEq, Eq, Error)]
pub enum OutputError {
    #[error("there are {actual} completions instead of {expected}")]
    Count { actual: usize, expected: usize },
    #[error("line {line} is not what the verifier gives for its text")]
    Line { line: usize },
}

/// Turns completions into the output of a shard. The worker uses it to write
/// an output and the broker to check one, so both apply the same rules.
#[derive(Debug, Clone)]
pub struct ShardEncoder<'a> {
    pub items: Range<u32>,
    pub rollouts_per_prompt: u32,
    /// The job's verifier and the expected answer of every item.
    pub verifier: Option<(&'a VerifierSpec, &'a [f64])>,
}

fn decode(output: &[u8]) -> impl Iterator<Item = Result<Completion, OutputError>> + '_ {
    output
        .split_inclusive(|&byte| byte == b'\n')
        .enumerate()
        .map(|(index, line)| {
            let record: Record =
                serde_json::from_slice(line).map_err(|_| OutputError::Line { line: index + 1 })?;
            Ok(Completion {
                text: record.text.into_owned(),
                tokens: record.tokens.map(Cow::into_owned),
                finish_reason: record.finish_reason,
            })
        })
}

impl ShardOutput {
    #[must_use]
    pub fn allows_audit_sample(&self, max_tokens: u32, places: &[u32]) -> bool {
        if max_tokens == 0
            || places.is_empty()
            || places.len() > crate::most_to_score(u32::MAX) as usize
        {
            return false;
        }
        let tokens = decode(&self.bytes)
            .map(|record| record.map(|value| crate::most_tokens(&value, max_tokens)))
            .collect::<Result<Vec<_>, _>>();
        tokens.is_ok_and(|counts| crate::sample::possible_sample(&counts, places))
    }
}

impl ShardEncoder<'_> {
    /// Number the completions, which are ordered by item and then rollout, and
    /// label them.
    ///
    /// # Panics
    ///
    /// Panics if the number of expected answers differs from that of the items.
    pub fn encode(&self, completions: &[Completion]) -> Result<ShardOutput, OutputError> {
        let rollouts = self.rollouts_per_prompt;
        let (actual, expected) = (
            completions.len(),
            self.items.len().saturating_mul(rollouts as usize),
        );
        if actual != expected {
            return Err(OutputError::Count { actual, expected });
        }
        if let Some((_, answers)) = self.verifier {
            assert_eq!(answers.len(), self.items.len(), "one answer per item");
        }

        let mut bytes = Vec::new();
        let mut passes = 0_u32;
        let slots = (0..self.items.len()).flat_map(|i| (0..rollouts).map(move |r| (i, r)));
        for ((index, rollout), completion) in slots.zip(completions) {
            let passed = self
                .verifier
                .map(|(verifier, answers)| verifier.passes(completion, answers[index]));
            passes += u32::from(passed == Some(true));
            let record = Record {
                item: self.items.start + index as u32,
                rollout,
                text: Cow::Borrowed(&completion.text),
                tokens: completion.tokens.as_deref().map(Cow::Borrowed),
                finish_reason: completion.finish_reason,
                passed,
            };
            serde_json::to_writer(&mut bytes, &record).expect("records are valid JSON");
            bytes.push(b'\n');
        }
        let mut metrics = BTreeMap::new();
        if self.verifier.is_some() && actual > 0 {
            let rate = f64::from(passes) / actual as f64;
            metrics.insert(PASS_RATE.to_string(), rate);
        }
        Ok(ShardOutput { bytes, metrics })
    }

    /// Repeat the work of [`ShardEncoder::encode`] on the text in an output, and
    /// return the completions and metrics. Fails unless the result is the same
    /// byte for byte.
    pub fn check(
        &self,
        output: &[u8],
    ) -> Result<(Vec<Completion>, BTreeMap<String, f64>), OutputError> {
        let lines = || output.split_inclusive(|&byte| byte == b'\n');
        let completions = decode(output).collect::<Result<Vec<_>, _>>()?;
        let honest = self.encode(&completions)?;
        let mut honest_lines = honest.bytes.split_inclusive(|&byte| byte == b'\n');
        match lines().position(|line| honest_lines.next() != Some(line)) {
            Some(index) => Err(OutputError::Line { line: index + 1 }),
            None => Ok((completions, honest.metrics)),
        }
    }
}
