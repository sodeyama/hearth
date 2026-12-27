//! Which completions of a shard an audit by likelihood scores (RFC-0006 §3.1).

use crate::completions::Completion;

/// Most completions that an audit scores. Even copies of one-word answers show in as many.
const MOST_COMPLETIONS: u32 = 128;

/// An audit takes no further completions once it has this many tokens to score. A text
/// that no scorer can finish within a lease would pass as unaudited.
const ENOUGH_TOKENS: u64 = 1 << 20;

/// Most completions that an audit scores in a shard with this many.
#[must_use]
pub fn most_to_score(completions: u32) -> u32 {
    completions.min(MOST_COMPLETIONS)
}

/// The most tokens that a completion can have. Its text has at least one byte for each,
/// and nobody scores a text that is longer than the job allows.
#[must_use]
pub fn most_tokens(completion: &Completion, max_tokens: u32) -> u32 {
    let tokens = completion.tokens.as_ref();
    let most = tokens.map_or(completion.text.len(), Vec::len);
    u32::try_from(most).unwrap_or(u32::MAX).min(max_tokens)
}

/// Draw the places of the completions to score, given the tokens of each. They are in
/// ascending order. `dice` returns numbers that are uniform in `[0, 1)`.
///
/// Whoever writes a shard must not be able to foresee the result.
pub fn draw_sample<E>(
    tokens: &[u32],
    mut dice: impl FnMut() -> Result<f64, E>,
) -> Result<Vec<u32>, E> {
    let mut places: Vec<_> = (0..tokens.len()).collect();
    let (mut drawn, mut to_score) = (0, 0);
    // Whether to go on depends on the completions so far and not on the next one.
    // Otherwise, long texts would be scored less often than others.
    while drawn < places.len().min(MOST_COMPLETIONS as usize) && to_score < ENOUGH_TOKENS {
        let left = (places.len() - drawn) as f64;
        let next = drawn + (dice()? * left) as usize;
        places.swap(drawn, next);
        to_score += u64::from(tokens[places[drawn]]);
        drawn += 1;
    }
    places.truncate(drawn);
    places.sort_unstable();
    Ok(places.into_iter().map(|place| place as u32).collect())
}

/// Could [`draw_sample`] have returned these places? They are sorted after the draw.
/// The largest contribution could have come last. Even without it, no earlier
/// prefix may have reached the token limit.
#[must_use]
pub fn possible_sample(tokens: &[u32], places: &[u32]) -> bool {
    let max = tokens.len().min(MOST_COMPLETIONS as usize);
    if places.is_empty() || places.len() > max || !places.is_sorted_by(|a, b| a < b) {
        return false;
    }
    let (mut total, mut largest) = (0, 0);
    for &place in places {
        let Some(&count) = tokens.get(place as usize) else {
            return false;
        };
        total += u64::from(count);
        largest = largest.max(count);
    }
    (places.len() == max || total >= ENOUGH_TOKENS) && total - u64::from(largest) < ENOUGH_TOKENS
}

/// Score a whole shard for review, in original order. Keep each request within
/// the same bounds as one audit, even if the last text takes it over the limit.
pub fn score_batches(tokens: &[u32]) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let mut next = 0;
    std::iter::from_fn(move || {
        let start = next;
        let mut total = 0;
        while next < tokens.len()
            && next - start < MOST_COMPLETIONS as usize
            && total < ENOUGH_TOKENS
        {
            total += u64::from(tokens[next]);
            next += 1;
        }
        (start < next).then_some(start..next)
    })
}
