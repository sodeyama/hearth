//! Which completions of a shard an audit scores (RFC-0006 §3.1).

use std::convert::Infallible;

use hearth_core::{Completion, FinishReason, Score, draw_sample, fits_model, most_tokens};

/// Numbers in `[0, 1)` that look random and are always the same.
fn dice(mut state: u64) -> impl FnMut() -> Result<f64, Infallible> {
    move || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        Ok(((mixed ^ (mixed >> 31)) >> 11) as f64 / (1_u64 << 53) as f64)
    }
}

fn draw(tokens: &[u32], seed: u64) -> Vec<u32> {
    draw_sample(tokens, dice(seed << 20)).unwrap()
}

#[test]
fn an_audit_scores_enough_completions_but_not_too_many_tokens() {
    // A small shard is scored as a whole.
    assert_eq!(draw(&[256; 5], 1), [0, 1, 2, 3, 4]);
    assert_eq!(draw(&[1; 128], 1).len(), 128);
    assert_eq!(draw(&[1; 129], 1).len(), 128);
    assert_eq!(draw(&[8_192; 1_000], 1).len(), 128);
    // Longer texts say more, and take longer to score.
    assert_eq!(draw(&[16_384; 1_000], 1).len(), 64);
    assert_eq!(draw(&[32_768; 1_000], 1).len(), 32);
    // The last one may be too much, but not two of them.
    assert_eq!(draw(&[30_000; 1_000], 1).len(), 35);
    assert_eq!(draw(&[], 1), [0; 0]);
}

#[test]
fn a_sample_has_different_places_in_order() {
    for seed in 0..200 {
        let places = draw(&[1; 130], seed);
        assert_eq!(places.len(), 128);
        assert!(places.is_sorted_by(|a, b| a < b), "{places:?}");
        assert!(places[127] < 130);
    }
    // The extremes of the dice are no exception.
    for throw in [0.0, 1.0 - f64::EPSILON / 2.0] {
        let places = draw_sample::<Infallible>(&[1; 100_000], || Ok(throw)).unwrap();
        assert_eq!(places.len(), 128);
        assert!(places.is_sorted_by(|a, b| a < b), "{places:?}");
        assert!(places[127] < 100_000);
    }
}

/// Otherwise a worker would write the places that nobody looks at without the model.
#[test]
fn every_place_is_as_likely_as_any_other() {
    let mut times = [0_u32; 256];
    for seed in 0..10_000 {
        for place in draw(&[256; 256], seed) {
            times[place as usize] += 1;
        }
    }
    for (place, &times) in times.iter().enumerate() {
        let off = (f64::from(times) - 5_000.0) / 50.0;
        assert!(off.abs() < 4.5, "place {place} was drawn {times} times");
    }
}

/// The long ones are the most work, so a cheat would begin with them.
#[test]
fn a_long_text_is_no_less_likely_to_be_scored() {
    let tokens: Vec<_> = (0..200).map(|n| [1, 32_768][n % 2]).collect();
    let (mut short, mut long) = (0, 0);
    for seed in 0..4_000 {
        let places = draw(&tokens, seed);
        long += places.iter().filter(|&place| place % 2 == 1).count();
        short += places.iter().filter(|&place| place % 2 == 0).count();
    }
    assert!(long > short, "{long} long ones and {short} short ones");
}

#[test]
fn a_text_has_no_more_tokens_than_bytes() {
    let completion = |text: &str, tokens: Option<Vec<u32>>| Completion {
        text: text.to_string(),
        tokens,
        finish_reason: FinishReason::Stop,
    };
    assert_eq!(most_tokens(&completion("To find", None), 100), 7);
    assert_eq!(most_tokens(&completion("詩", None), 100), 3);
    assert_eq!(most_tokens(&completion("詩", Some(vec![1, 2])), 100), 2);
    // Nobody scores a text that is longer than the job allows.
    assert_eq!(most_tokens(&completion(&"1".repeat(300), None), 100), 100);
    assert_eq!(most_tokens(&completion("a", Some(vec![1; 300])), 100), 100);
}

/// A few completions of a large shard end early. Each says as much against it as in
/// RFC-0006 §5, where it takes two, and an honest one says next to nothing.
#[test]
fn cheap_work_among_honest_work_shows_in_a_sample() {
    let refuted = |length: u32, cheap: u32| {
        let score = |place: u32| Score {
            temperature: 0.0,
            foreign: if place % 100 < cheap { 12.0 } else { -0.1 },
        };
        let found = (0..1_000).filter(|&seed| {
            let places = draw(&[length; 4_000], seed);
            let scores: Vec<_> = places.into_iter().map(score).collect();
            !fits_model(&scores)
        });
        found.count()
    };
    // The shares that RFC-0006 §3.1 promises, in 1,000 shards.
    for (length, cheap, share) in [
        (256, 0, 0),
        (256, 1, 367),
        (256, 2, 728),
        (256, 5, 989),
        (256, 10, 1_000),
        (32_768, 0, 0),
        (32_768, 1, 41),
        (32_768, 2, 134),
        (32_768, 5, 480),
        (32_768, 10, 844),
    ] {
        let found = refuted(length, cheap);
        assert!(found.abs_diff(share) < 60, "{length} {cheap}: {found}");
    }
}

#[test]
fn the_sample_must_be_one_the_broker_could_have_drawn() {
    use hearth_core::sample::possible_sample;

    for places in [&[][..], &[0], &[0, 0], &[1, 0], &[0, 2], &[0, u32::MAX]] {
        assert!(!possible_sample(&[1, 2], places));
    }
    assert!(possible_sample(&[1, 2], &[0, 1]));
    let many: Vec<_> = (0..129).collect();
    assert!(!possible_sample(&[0; 129], &many));
    assert!(possible_sample(&[0; 129], &many[1..]));

    let mut tokens = [32_768; 130];
    assert!(!possible_sample(&tokens, &many[..31]));
    assert!(possible_sample(&tokens, &many[..32]));
    assert!(!possible_sample(&tokens, &many[..33]));
    tokens[32] = 1;
    // The last place in the sorted list need not have been drawn last.
    assert!(possible_sample(&tokens, &many[..33]));
    assert!(!possible_sample(&tokens, &many[..34]));
    for (i, count) in tokens.iter_mut().enumerate() {
        *count = [0, 17_220, 32_768][i % 3];
    }
    for seed in 0..500 {
        assert!(possible_sample(&tokens, &draw(&tokens, seed)));
    }
}

#[test]
fn a_review_covers_every_place_within_the_limits_of_an_audit() {
    use hearth_core::sample::score_batches;

    assert!(score_batches(&[]).next().is_none());
    let mut tokens = vec![30_000; 35];
    tokens.extend([0; 129]);
    assert_eq!(
        score_batches(&tokens).collect::<Vec<_>>(),
        [0..35, 35..163, 163..164]
    );
    assert_eq!(
        score_batches(&[32_768; 64]).collect::<Vec<_>>(),
        [0..32, 32..64]
    );
}
