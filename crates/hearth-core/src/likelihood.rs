//! Whether the model named in a job wrote a text (RFC-0006 §2).

use serde::Deserialize;

use crate::completions::{Completion, FinishReason};
use crate::generation::GenerationParams;

/// Below this temperature, rounding decides between tokens that are equally
/// likely, so texts are scored at this one.
const MIN_TEMPERATURE: f64 = 0.2;

/// Score of a text whose length alone rules it out.
const IMPOSSIBLE: f64 = 1_000.0;

/// Smallest `max_tokens` of a job that audits by likelihood. Below 5, the slack
/// for the length of a text would cover one that says nothing at all.
pub const MIN_MAX_TOKENS: u32 = 16;

/// How many ordinary completions one invented completion has to stand out from.
/// Large values find a few bad ones, small ones a slight shift in all.
const DILUTION: f64 = 32.0;

/// An honest shard does not fit its model at most once in this many times.
const ERROR_ODDS: f64 = 1e6;

/// What a runtime reports about one completion.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Likelihood {
    /// Tokens of the text, without the one that ends it.
    pub tokens: u32,
    /// Logarithm of how much likelier the text is at 4/3 of the temperature.
    pub hotter: f64,
    /// Logarithm of how much likelier the text is at 4/5 of the temperature.
    pub colder: f64,
}

/// Temperature at which a runtime has to score the texts of a job.
#[must_use]
pub fn scoring_temperature(params: &GenerationParams) -> f64 {
    params.temperature.max(MIN_TEMPERATURE)
}

/// Most tokens that a runtime has to score. Any longer text is ruled out.
#[must_use]
pub fn most_tokens(params: &GenerationParams) -> u32 {
    params.max_tokens + slack(params)
}

/// The auditor splits the text into tokens again, which can change their number a
/// little.
fn slack(params: &GenerationParams) -> u32 {
    4 + params.max_tokens / 10
}

/// How strongly a completion speaks against having been written by the model, as
/// a logarithm. The model writes texts that score `s` or more at most once in
/// `exp(s)` times.
#[must_use]
pub fn score(found: &Likelihood, completion: &Completion, params: &GenerationParams) -> f64 {
    let cut_off = completion.finish_reason == FinishReason::Length;
    if found.tokens > most_tokens(params)
        || (cut_off && found.tokens + slack(params) < params.max_tokens)
    {
        return IMPOSSIBLE;
    }
    if params.temperature < MIN_TEMPERATURE {
        return found.hotter; // Of course the text is colder.
    }
    let (low, high) = (
        found.hotter.min(found.colder),
        found.hotter.max(found.colder),
    );
    high + ((1.0 + (low - high).exp()) / 2.0).ln()
}

/// Whether the model can have written completions with these scores.
#[must_use]
pub fn fits_model(scores: &[f64]) -> bool {
    let evidence: f64 = scores
        .iter()
        .map(|score| {
            // The same as ln(1 + (exp(score) - 1) / DILUTION), without overflow.
            let rest = (DILUTION - 1.0) * (-score.max(0.0)).exp() + (score.min(0.0)).exp();
            score.max(0.0) + (rest / DILUTION).ln()
        })
        .sum();
    evidence <= ERROR_ODDS.ln()
}

/// Whether two workers scored the same completions with the same model. Runtimes
/// compute scores in float32, so those of any two machines are almost equal.
#[must_use]
pub fn scores_agree(a: &[f64], b: &[f64]) -> bool {
    let close = |(a, b): (&f64, &f64)| (a - b).abs() <= (0.01 * a.abs().max(b.abs())).max(0.05);
    a.len() == b.len() && a.iter().zip(b).all(close)
}
