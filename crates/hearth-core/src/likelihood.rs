//! Whether the model named in a job wrote a text (RFC-0006 §2).

use serde::{Deserialize, Serialize};

use crate::generation::GenerationParams;

/// Below this temperature, rounding decides between tokens that are equally
/// likely, so texts are scored at this one.
const MIN_TEMPERATURE: f64 = 0.2;

/// Score of a text that the model cannot have written, for example because it is
/// too long.
const IMPOSSIBLE: f64 = 1_000.0;

/// How many ordinary completions one invented completion has to stand out from.
/// Large values find a few bad ones, small ones a slight shift in all.
const DILUTION: f64 = 32.0;

/// An honest shard does not fit its model at most once in this many times.
const ERROR_ODDS: f64 = 1e6;

/// How many numbers a score has. Each could refute an honest shard by accident.
const NUMBERS: f64 = 2.0;

/// How often the pen changes hands, per token.
const SWITCHED: f64 = 1.0 / 32.0;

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
    /// what comes before them in the shard.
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
    /// How much likelier each token is from either of two copyists than from the model.
    /// The last pair stands for the end of the text, if the model stopped.
    pub ahead: Vec<[f64; 2]>,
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

/// Score each completion of a shard. `None` stands for a text that the model cannot
/// write.
#[must_use]
pub fn scores(found: &[Option<Likelihood>], params: &GenerationParams) -> Vec<Score> {
    let score = |found: &Option<Likelihood>| {
        let Some(found) = found else {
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
            copied: copied(&found.ahead),
        }
    };
    found.iter().map(score).collect()
}

/// Logarithm of how much likelier a text is if copyists helped the model to write it.
/// Any such helpers would do, because none can beat the model at explaining the
/// model's own texts. These stand for most ways to save work.
fn copied(ahead: &[[f64; 2]]) -> f64 {
    let mut likelier = 0.0;
    // Who holds the pen: the model, or one of the copyists.
    let mut pen = [1.0 / 3.0; 3];
    for [guessed, read] in ahead {
        let wrote = [pen[0], pen[1] * guessed, pen[2] * read];
        let anyone: f64 = wrote.iter().sum();
        likelier += anyone.ln();
        pen = wrote.map(|one| {
            let one = one / anyone;
            one * (1.0 - SWITCHED) + (1.0 - one) * SWITCHED / 2.0
        });
    }
    likelier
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
