//! Parameters of the workloads that generate text (RFC-0003 §4).

use serde::Deserialize;

use crate::models::WorkloadSpec;

/// `[workload.params]` of `rl.rollout`, `data.synth`, and `eval.shard`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GenerationParams {
    /// Field of a dataset item that holds the user message.
    pub prompt_field: String,
    /// Completions per dataset item.
    pub rollouts_per_prompt: u32,
    /// Longest completion, in tokens.
    pub max_tokens: u32,
    /// `0` picks the most likely token.
    pub temperature: f64,
    pub seed: u32,
}

impl Default for GenerationParams {
    fn default() -> Self {
        Self {
            prompt_field: "prompt".to_string(),
            rollouts_per_prompt: 1,
            max_tokens: 512,
            temperature: 0.0,
            seed: 0,
        }
    }
}

impl GenerationParams {
    /// Read and check the parameters of a workload.
    pub fn from_workload(workload: &WorkloadSpec) -> Result<Self, String> {
        let table: toml::Table = workload.params.clone().into_iter().collect();
        let params: Self = table
            .try_into()
            .map_err(|err: toml::de::Error| err.message().to_string())?;
        if params.prompt_field.is_empty() {
            return Err("prompt_field must be non-empty".to_string());
        }
        if !(1..=256).contains(&params.rollouts_per_prompt) {
            return Err("rollouts_per_prompt must be between 1 and 256".to_string());
        }
        if !(1..=32_768).contains(&params.max_tokens) {
            return Err("max_tokens must be between 1 and 32768".to_string());
        }
        if !(0.0..=2.0).contains(&params.temperature) {
            return Err("temperature must be between 0 and 2".to_string());
        }
        Ok(params)
    }
}
