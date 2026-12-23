//! Output of the workloads that generate text (RFC-0003 §4).

use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Why the model stopped writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FinishReason {
    Stop,
    Length,
}

/// One answer of a model.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Completion {
    pub text: String,
    pub finish_reason: FinishReason,
}

/// One line of a shard's output.
#[derive(Serialize)]
struct Record {
    item: u32,
    rollout: u32,
    text: String,
    finish_reason: FinishReason,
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
}

/// Turns completions into the output of a shard.
#[derive(Debug, Clone)]
pub struct ShardEncoder {
    pub items: Range<u32>,
    pub rollouts_per_prompt: u32,
}

impl ShardEncoder {
    /// Number the completions, which are ordered by item and then rollout.
    pub fn encode(&self, completions: Vec<Completion>) -> Result<ShardOutput, OutputError> {
        let rollouts = self.rollouts_per_prompt;
        let (actual, expected) = (
            completions.len(),
            self.items.len().saturating_mul(rollouts as usize),
        );
        if actual != expected {
            return Err(OutputError::Count { actual, expected });
        }
        let mut bytes = Vec::new();
        let slots = (0..self.items.len()).flat_map(|i| (0..rollouts).map(move |r| (i, r)));
        for ((index, rollout), completion) in slots.zip(completions) {
            let record = Record {
                item: self.items.start + index as u32,
                rollout,
                text: completion.text,
                finish_reason: completion.finish_reason,
            };
            serde_json::to_writer(&mut bytes, &record).expect("records are valid JSON");
            bytes.push(b'\n');
        }
        Ok(ShardOutput {
            bytes,
            metrics: BTreeMap::new(),
        })
    }
}
