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

/// How uncertain a random number is, in logits, because text is written in float16 and
/// scored in float32. Larger errors are forgiven as well, up to three times as much at
/// temperature 1.
const ROUNDING: f64 = 0.1;

/// How often a number may be no explanation at all for a token. It limits what each
/// token can prove, if many of a text are looked at together.
const STRAY: f64 = 1.0 / 32.0;

/// The same where only one token of a text is looked at. Even two texts of a shard that
/// went wrong like this hardly ever refute it.
const LONE_STRAY: f64 = 1e-6;

/// The least probability of anything. A machine may round whatever is below it to nothing.
const LEAST: f64 = 1e-30;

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
    /// Logarithm of how much likelier the text is if parts of it, or a single token,
    /// were not chosen by the random numbers of the shard. It may be a copy, for example,
    /// or end too early.
    pub foreign: f64,
}

impl From<[f64; 2]> for Score {
    fn from([temperature, foreign]: [f64; 2]) -> Self {
        Self {
            temperature,
            foreign,
        }
    }
}

impl From<Score> for [f64; 2] {
    fn from(score: Score) -> Self {
        [score.temperature, score.foreign]
    }
}

/// What a runtime reports about one completion.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Likelihood {
    /// For each token, the random number that had to choose it, and how likely the model
    /// was to choose one below it, the token itself, and one above it, by their place in
    /// the vocabulary. The last entry stands for the end of the text, if the model stopped.
    pub chosen: Vec<[f64; 4]>,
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
            // Of course the text is colder, and hardly anything was left to chance.
            return Score::from([found.hotter, 0.0]);
        }
        let higher = found.hotter.max(found.colder);
        let ratios = (found.hotter - higher).exp() + (found.colder - higher).exp();
        Score {
            temperature: higher + (ratios / 2.0).ln(),
            foreign: foreign(&found.chosen, params),
        }
    };
    found.iter().map(score).collect()
}

/// Logarithm of how much likelier a text is if somebody who does not know the random
/// numbers wrote parts of it, or chose one token.
fn foreign(chosen: &[[f64; 4]], params: &GenerationParams) -> f64 {
    let follow = |&token: &[f64; 4]| numbers_choose(token, params.temperature);
    let fits: Vec<f64> = chosen.iter().map(follow).collect();
    let parts = parts_are_foreign(&fits);
    let limit = f64::from(params.max_tokens).max(fits.len() as f64);
    let higher = parts.max(0.0);
    let one = one_is_foreign(&fits, limit) * (-higher).exp();
    higher + f64::midpoint((parts - higher).exp(), one).ln()
}

/// Somebody else may write any parts of the text. Returns a logarithm.
fn parts_are_foreign(fits: &[f64]) -> f64 {
    let mut likelier = 0.0;
    // How likely it is that somebody else holds the pen.
    let mut other = 0.5;
    for fit in fits {
        let ratio = 1.0 / (fit * (1.0 - STRAY) + STRAY);
        let anyone = 1.0 - other + other * ratio;
        likelier += anyone.ln();
        other *= ratio / anyone;
        other = other * (1.0 - SWITCHED) + (1.0 - other) * SWITCHED;
    }
    likelier
}

/// Somebody else chooses one token. In half of all cases it is the last one, because a
/// text that ends early is less work. Otherwise it is the n-th with a probability in
/// proportion to 1/n, or none if the text is shorter than that.
fn one_is_foreign(fits: &[f64], limit: f64) -> f64 {
    let ratio = |fit: &f64| 1.0 / (fit * (1.0 - LONE_STRAY) + LONE_STRAY);
    let last = fits.last().map_or(1.0, ratio);
    // The sum of 1/n up to the limit is at most this.
    let all = 1.0 + limit.ln();
    let weigh = |(place, fit)| (ratio(fit) - 1.0) / (all * (place as f64 + 1.0));
    let any = 1.0 + fits.iter().enumerate().map(weigh).sum::<f64>();
    f64::midpoint(last, any)
}

/// How much likelier a token is for somebody who follows the random numbers than for
/// somebody who only knows the model. Without rounding, a number chooses the token whose
/// range it falls into, and the range is as wide as the token is likely. Here, the odds of
/// the number are uncertain, and follow a logistic distribution.
///
/// The width is never the difference of two sums. In float32, nothing would be left of it
/// for an unlikely token, or something else on each machine.
fn numbers_choose([number, shares @ ..]: [f64; 4], temperature: f64) -> f64 {
    let [below, itself, above] = shares.map(|share| share.max(LEAST));
    let sharpness = temperature / ROUNDING;
    let number = number.min(1.0 - f64::EPSILON);
    let odds = number / (1.0 - number);
    // How likely the uncertain number is to be above the lower end of the range, and
    // below the upper one.
    let above_lower = 1.0 / (1.0 + (below / (itself + above) / odds).powf(sharpness));
    let below_upper = 1.0 / (1.0 + (above / (below + itself) * odds).powf(sharpness));
    let width = sharpness * ((itself / below).ln_1p() + (itself / above).ln_1p());
    // The same as the difference of the two distribution functions.
    above_lower * below_upper * -(-width).exp_m1() / itself
}

/// Limit used by [`fits_model`] for either number (RFC-0006 §2.3).
#[must_use]
pub fn evidence_limit() -> f64 {
    (NUMBERS * ERROR_ODDS).ln()
}

fn weigh(log: f64) -> f64 {
    // The same as ln(1 + (exp(log) - 1) / DILUTION), without overflow.
    let rest = (DILUTION - 1.0) * (-log.max(0.0)).exp() + log.min(0.0).exp();
    log.max(0.0) + (rest / DILUTION).ln()
}

/// Log evidence against the model. A verdict uses only the named completions.
#[must_use]
pub fn evidence(scores: &[Score]) -> f64 {
    let sum = |number: fn(&Score) -> f64| -> f64 { scores.iter().map(number).map(weigh).sum() };
    sum(|score| score.temperature).max(sum(|score| score.foreign))
}

/// Whether the model can have written completions with these scores.
#[must_use]
pub fn fits_model(scores: &[Score]) -> bool {
    evidence(scores) <= evidence_limit()
}

/// How much evidence someone choosing the sample could have found (RFC-0008 §5.3).
/// This ignores the token limit. The strongest set may differ for each number.
/// Each term increases with that number, so its largest terms give the bound.
#[must_use]
pub fn strongest_evidence(scores: &[Score], count: usize) -> f64 {
    let strongest = |number: fn(&Score) -> f64| -> f64 {
        let mut values: Vec<_> = scores.iter().map(number).collect();
        if count < values.len() {
            values.select_nth_unstable_by(count, |a, b| b.total_cmp(a));
            values.truncate(count);
        }
        values.into_iter().map(weigh).sum()
    };
    strongest(|score| score.temperature).max(strongest(|score| score.foreign))
}

/// Whether two workers scored the same completions with the same model. Runtimes
/// compute in float32, so the scores of any two machines are almost equal.
#[must_use]
pub fn scores_agree(a: &[Score], b: &[Score]) -> bool {
    let close = |a: f64, b: f64| (a - b).abs() <= (0.01 * a.abs().max(b.abs())).max(0.05);
    let both = |(a, b): (&Score, &Score)| {
        close(a.temperature, b.temperature) && close(a.foreign, b.foreign)
    };
    a.len() == b.len() && a.iter().zip(b).all(both)
}
