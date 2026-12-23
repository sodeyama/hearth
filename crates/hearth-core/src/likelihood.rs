//! Whether the model named in a job wrote a text (RFC-0006 §2).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::completions::{Completion, FinishReason};
use crate::generation::GenerationParams;

/// Below this temperature, rounding decides between tokens that are equally
/// likely, so texts are scored at this one.
const MIN_TEMPERATURE: f64 = 0.2;

/// Score of a text that the model cannot have written, for example because it is
/// too long.
const IMPOSSIBLE: f64 = 1_000.0;

/// Smallest `max_tokens` of a job that audits by likelihood. Below 5, the slack
/// for the length of a text would cover one that says nothing at all.
pub const MIN_MAX_TOKENS: u32 = 16;

/// How many ordinary completions one invented completion has to stand out from.
/// Large values find a few bad ones, small ones a slight shift in all.
const DILUTION: f64 = 32.0;

/// An honest shard does not fit its model at most once in this many times.
const ERROR_ODDS: f64 = 1e6;

/// How many numbers a score has. Each could refute an honest shard by accident.
const NUMBERS: f64 = 2.0;

/// How many tokens a copyist looks back to find out what comes next.
const CONTEXT: usize = 3;

/// How often copying begins or ends, per token.
const SWITCHED: f64 = 1.0 / 32.0;

/// No token counts as less likely than this. A text may be split into other
/// tokens than the model chose, and those can look almost impossible.
const RAREST: f64 = 1e-3;

/// How strongly a completion speaks against having been written by the model. The
/// model writes texts for which a given one of these is `s` or more at most once in
/// `exp(s)` times.
///
/// The two are not combined, because one of them is often easy to guess. A scorer
/// has to get both right.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f64; 2]", into = "[f64; 2]")]
pub struct Score {
    /// Logarithm of how much likelier the text is at another temperature.
    pub temperature: f64,
    /// Logarithm of how much likelier the text is if parts of it were copied from
    /// earlier completions of the shard.
    pub copied: f64,
}

impl From<[f64; 2]> for Score {
    fn from([temperature, copied]: [f64; 2]) -> Self {
        Self {
            temperature,
            copied,
        }
    }
}

impl From<Score> for [f64; 2] {
    fn from(score: Score) -> Self {
        [score.temperature, score.copied]
    }
}

/// What a runtime reports about one completion.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Likelihood {
    /// The tokens of the text, and the one that ends it if the model stopped.
    /// Each comes with the logarithm of its probability.
    pub tokens: Vec<(u32, f64)>,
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

/// Score each completion of a shard.
///
/// The completions have to be in the order of the output, because each is compared
/// with those before it. `None` stands for a text that the model cannot write.
///
/// # Panics
///
/// Panics if there is not one entry per completion.
#[must_use]
pub fn scores(
    found: &[Option<Likelihood>],
    completions: &[Completion],
    params: &GenerationParams,
) -> Vec<Score> {
    assert_eq!(found.len(), completions.len(), "one entry per completion");
    let long_enough = |found: &&Likelihood, completion: &Completion| {
        completion.finish_reason != FinishReason::Length
            || found.tokens.len() + slack(params) as usize >= params.max_tokens as usize
    };
    let mut copyist = Copyist::default();
    let score = |(found, completion): (&Option<Likelihood>, &Completion)| {
        let found = found.as_ref();
        let Some(found) = found.filter(|found| long_enough(found, completion)) else {
            return Score::from([IMPOSSIBLE, 0.0]);
        };
        if params.temperature < MIN_TEMPERATURE {
            // Of course the text is colder, and rollouts are alike.
            return Score::from([found.hotter, 0.0]);
        }
        let higher = found.hotter.max(found.colder);
        let ratios = (found.hotter - higher).exp() + (found.colder - higher).exp();
        Score {
            temperature: higher + (ratios / 2.0).ln(),
            copied: copyist.compare(&found.tokens),
        }
    };
    found.iter().zip(completions).map(score).collect()
}

/// Somebody who runs no model and repeats what the texts before this one say. Any
/// such rule for writing texts would do here, because it cannot beat the model at
/// explaining the model's own texts. This one stands for most ways to save work.
#[derive(Default)]
struct Copyist {
    /// How often each context occurred.
    contexts: HashMap<[u32; CONTEXT], u32>,
    /// How often each token followed on a context.
    followers: HashMap<([u32; CONTEXT], u32), u32>,
}

impl Copyist {
    /// Logarithm of how much likelier this text is if a copyist helped the model
    /// to write it. Then learn from it. Repetition within the text does not count,
    /// because a model that repeats itself may do so in tokens that nobody expects.
    fn compare(&mut self, tokens: &[(u32, f64)]) -> f64 {
        let mut likelier = 0.0;
        // Who holds the pen: the model or the copyist.
        let (mut model, mut copyist) = (0.5, 0.5);
        for (context, token, log) in in_context(tokens) {
            if let Some(&all) = self.contexts.get(&context) {
                let same = self.followers.get(&(context, token)).unwrap_or(&0);
                let copied = f64::from(*same) / f64::from(all);
                copyist *= copied / log.exp().max(RAREST);
            } // Otherwise there is nothing to copy, and both write the same.
            let both = model + copyist;
            likelier += both.ln();
            let passed_on = SWITCHED * (model - copyist) / both;
            (model, copyist) = (model / both - passed_on, copyist / both + passed_on);
        }
        for (context, token, _) in in_context(tokens) {
            *self.contexts.entry(context).or_default() += 1;
            *self.followers.entry((context, token)).or_default() += 1;
        }
        likelier
    }
}

/// Each token with those before it. No token has the number that stands for the
/// start of the text.
fn in_context(tokens: &[(u32, f64)]) -> impl Iterator<Item = ([u32; CONTEXT], u32, f64)> {
    let mut context = [u32::MAX; CONTEXT];
    tokens.iter().map(move |&(token, log)| {
        let before = context;
        context.rotate_left(1);
        context[CONTEXT - 1] = token;
        (before, token, log)
    })
}

/// Whether the model can have written completions with these scores.
#[must_use]
pub fn fits_model(scores: &[Score]) -> bool {
    let evidence = |number: fn(&Score) -> f64| -> f64 {
        let weigh = |log: f64| {
            // The same as ln(1 + (exp(log) - 1) / DILUTION), without overflow.
            let rest = (DILUTION - 1.0) * (-log.max(0.0)).exp() + log.min(0.0).exp();
            log.max(0.0) + (rest / DILUTION).ln()
        };
        scores.iter().map(number).map(weigh).sum()
    };
    let highest = evidence(|score| score.temperature).max(evidence(|score| score.copied));
    highest <= (NUMBERS * ERROR_ODDS).ln()
}

/// Whether two workers scored the same completions with the same model. Runtimes
/// compute in float32, so the scores of any two machines are almost equal.
#[must_use]
pub fn scores_agree(a: &[Score], b: &[Score]) -> bool {
    let close = |a: f64, b: f64| (a - b).abs() <= (0.01 * a.abs().max(b.abs())).max(0.05);
    let both =
        |(a, b): (&Score, &Score)| close(a.temperature, b.temperature) && close(a.copied, b.copied);
    a.len() == b.len() && a.iter().zip(b).all(both)
}
