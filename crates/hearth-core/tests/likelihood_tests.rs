//! Rules of RFC-0006 §2 for telling who wrote a text.

use hearth_core::{
    GenerationParams, Likelihood, Score, fits_model, scores, scores_agree, scoring_temperature,
};

fn params(temperature: f64) -> GenerationParams {
    GenerationParams {
        temperature,
        ..GenerationParams::default()
    }
}

/// A text about which the random numbers say nothing, because the model was certain.
fn found(hotter: f64, colder: f64) -> Likelihood {
    Likelihood {
        chosen: vec![[0.5, 0.0, 1.0, 0.0]; 50],
        hotter,
        colder,
    }
}

/// A text about which the temperatures say nothing.
fn written(chosen: Vec<[f64; 4]>) -> Likelihood {
    Likelihood {
        chosen,
        hotter: 0.0,
        colder: 0.0,
    }
}

/// Logits of a model with three tokens, which depend on how long the text is.
const LOGITS: [[f64; 3]; 4] = [
    [0.0, 1.0, 3.0],
    [2.0, 2.0, -1.0],
    [0.5, 0.0, 0.0],
    [6.0, 0.0, 1.0],
];

/// How likely the model is to choose each token at temperature 0.8.
fn chances(step: usize) -> [f64; 3] {
    softmax(LOGITS[step % 4], 0.8)
}

fn softmax(logits: [f64; 3], temperature: f64) -> [f64; 3] {
    let weights = logits.map(|logit| (logit / temperature).exp());
    let sum: f64 = weights.iter().sum();
    weights.map(|weight| weight / sum)
}

/// The token that a number chooses.
fn choose(number: f64, chances: [f64; 3]) -> usize {
    let sums = [chances[0], chances[0] + chances[1]];
    sums.iter().filter(|&&sum| number > sum).count()
}

/// What a runtime reports about a token.
fn report(number: f64, chances: [f64; 3], token: usize) -> [f64; 4] {
    let sum = |range: &[f64]| range.iter().sum();
    let (below, above) = (sum(&chances[..token]), sum(&chances[token + 1..]));
    [number, below, chances[token], above]
}

/// Numbers from 0 to 1 without a pattern that matters here, others for each `text`.
fn numbers(text: usize) -> impl Iterator<Item = f64> {
    (0..).map(move |step| {
        let place = (text * 10_007 + step) as f64;
        (place * 0.618_033_988_749_895 + (place * 0.414_213_562_373_095).sin() * 43.7)
            .rem_euclid(1.0)
            .max(1e-9)
    })
}

/// A text whose tokens were chosen by the numbers of `source`, and handed in as `text`.
fn copy(source: usize, text: usize, length: usize) -> Vec<[f64; 4]> {
    let pairs = numbers(source).zip(numbers(text)).take(length);
    pairs
        .enumerate()
        .map(|(step, (chosen_by, number))| {
            let chances = chances(step);
            report(number, chances, choose(chosen_by, chances))
        })
        .collect()
}

/// Scores of texts that were written at temperature 0.8.
fn judge(texts: &[Likelihood]) -> Vec<Score> {
    judge_at(0.8, texts)
}

fn judge_at(temperature: f64, texts: &[Likelihood]) -> Vec<Score> {
    let texts: Vec<_> = texts.iter().cloned().map(Some).collect();
    scores(&texts, &params(temperature))
}

fn foreign(chosen: Vec<[f64; 4]>) -> f64 {
    judge(&[written(chosen)])[0].foreign
}

/// The first number of a score. The second one says nothing here.
fn score_at(temperature: f64, hotter: f64, colder: f64) -> f64 {
    let score = judge_at(temperature, &[found(hotter, colder)])[0];
    assert_eq!(score.foreign, 0.0);
    score.temperature
}

/// Whether the model fits if one of the two numbers has these values. The other one
/// says nothing.
fn fits(numbers: &[f64]) -> bool {
    let judge = |score: fn(f64) -> [f64; 2]| {
        let scores: Vec<_> = numbers.iter().map(|&number| score(number).into()).collect();
        fits_model(&scores)
    };
    let fits = judge(|number| [number, 0.0]);
    assert_eq!(judge(|number| [0.0, number]), fits);
    fits
}

#[test]
fn a_score_is_the_logarithm_of_the_mean_ratio() {
    let score = |hotter, colder| score_at(0.8, hotter, colder);
    let expected = f64::midpoint(2.0_f64.exp(), (-1.0_f64).exp()).ln();
    assert!((score(2.0, -1.0) - expected).abs() < 1e-12);
    assert!((score(-1.0, 2.0) - expected).abs() < 1e-12);
    // Neither side overflows or vanishes, however long the text is.
    assert!((score(5_000.0, -9_000.0) - (5_000.0 - 2.0_f64.ln())).abs() < 1e-9);
    assert!((score(-5_000.0, -5_000.0) + 5_000.0).abs() < 1e-9);
}

/// Otherwise a scorer who ran nothing could send what every long text gets.
#[test]
fn long_texts_do_not_all_get_the_same_score() {
    let score = |hotter, colder| judge(&[found(hotter, colder)]);
    assert!(!scores_agree(&score(-31.0, -22.0), &score(-33.0, -24.0)));
    assert!(!scores_agree(&score(-31.0, -22.0), &score(-300.0, -250.0)));
    assert!(scores_agree(&score(-31.0, -22.0), &score(-31.0, -22.001)));
}

/// The model has few tokens, so every text can be tried.
#[test]
fn the_mean_ratio_of_honest_texts_is_one() {
    let steps = 6;
    let (mut mean, mut highest) = (0.0, 0.0);
    for text in 0..3_usize.pow(steps) {
        let total = |temperature: f64| -> f64 {
            let log = |step: usize| {
                let token = text / 3_usize.pow(step as u32) % 3;
                softmax(LOGITS[step % 4], temperature)[token].ln()
            };
            (0..steps as usize).map(log).sum()
        };
        let score = judge(&[Likelihood {
            hotter: total(0.8 * 4.0 / 3.0) - total(0.8),
            colder: total(0.8 * 4.0 / 5.0) - total(0.8),
            ..found(0.0, 0.0)
        }])[0];
        mean += (total(0.8) + score.temperature).exp();
        highest = f64::max(highest, score.temperature);
    }
    assert!((mean - 1.0).abs() < 1e-12, "{mean}");
    assert!(highest > 0.5, "no text looked wrong: {highest}");
}

/// The same for the other number, for a writer who uses the numbers, but not exactly:
/// their log-odds are off by a random amount with a logistic distribution.
#[test]
fn whoever_follows_the_numbers_is_not_blamed_on_average() {
    let odds = |share: f64| (share / (1.0 - share)).ln();
    let followed = |number: f64, chances: [f64; 3], token: usize| {
        let below = |share: f64| 1.0 / (1.0 + (8.0 * (odds(number) - odds(share))).exp());
        let sums = [0.0, chances[0], chances[0] + chances[1], 1.0];
        below(sums[token + 1]) - below(sums[token])
    };
    let steps = 5;
    for numbers in (0..40).map(|text| numbers(text).take(steps).collect::<Vec<_>>()) {
        let (mut all, mut mean, mut highest) = (0.0, 0.0, 0.0);
        for text in 0..3_usize.pow(steps as u32) {
            let token = |step: usize| text / 3_usize.pow(step as u32) % 3;
            let each = (0..steps).map(|step| followed(numbers[step], chances(step), token(step)));
            let probability: f64 = each.product();
            let chosen = (0..steps).map(|step| report(numbers[step], chances(step), token(step)));
            let score = foreign(chosen.collect());
            all += probability;
            mean += probability * score.exp();
            highest = f64::max(highest, score);
        }
        assert!((all - 1.0).abs() < 1e-9, "{all}");
        assert!(mean < 1.0, "{mean}");
        assert!(highest > 3.0, "no text looked foreign: {highest}");
    }
}

/// Nobody rounds as the rule says, so this tries the worst case: all errors in the same
/// direction.
#[test]
fn small_errors_of_the_logits_are_forgiven() {
    let mean = |temperature: f64, logits: [f64; 3], error: f64| {
        let scorer = softmax(logits, temperature);
        // The tokens on either side of a limit are off by half of this.
        let writer = |split: usize| {
            let off = |token| if token < split { error } else { -error } / 2.0;
            softmax(
                [0, 1, 2].map(|token| logits[token] + off(token)),
                temperature,
            )
        };
        let average = |split| {
            let texts = (0..4_000).map(|place| {
                let number = (f64::from(place) + 0.5) / 4_000.0;
                let chosen = vec![report(number, scorer, choose(number, writer(split)))];
                judge_at(temperature, &[written(chosen)])[0].foreign.exp()
            });
            texts.sum::<f64>() / 4_000.0
        };
        f64::max(average(1), average(2))
    };
    // RFC-0006 §2.3 has the same limits.
    for (temperature, most) in [
        (0.2, 0.09),
        (0.3, 0.17),
        (0.5, 0.23),
        (0.8, 0.28),
        (1.5, 0.34),
    ] {
        for logits in LOGITS {
            for error in [0.0, most / 2.0, most] {
                let mean = mean(temperature, logits, error);
                assert!(mean < 1.0, "{temperature} {logits:?} {error} {mean}");
            }
        }
        assert!(mean(temperature, LOGITS[1], 5.0 * most) > 1.5);
    }
}

/// Every scorer has to arrive at the same number. This one comes from a second
/// implementation of RFC-0006 §2.2, in Python.
#[test]
fn foreign_tokens_are_weighed_as_the_rfc_says() {
    let chosen = [
        [0.5, 0.0, 1.0, 0.0],
        [0.25, 0.2, 0.1, 0.7],
        [0.25, 0.3, 0.1, 0.6],
        [0.9, 0.05, 0.05, 0.9],
        [0.1, 0.099_999_9, 5e-8, 0.900_000_05],
        [0.999, 0.0, 0.99, 0.01],
        [0.03, 0.6, 0.3, 0.1],
        [1.0, 0.99, 0.01, 0.0],
        [0.7, 1e-9, 1e-9, 0.999_999_998],
        [0.42, 0.41, 0.09, 0.5],
    ];
    let score = foreign(chosen.to_vec());
    assert!((score - 10.048_290_814_6).abs() < 1e-6, "{score}");
}

/// Two machines compute almost the same probabilities, and must not disagree about a
/// number at the edge of a range.
#[test]
fn a_tiny_difference_does_not_change_a_score() {
    let score = |number, logits: [f64; 3], token| {
        let chosen = report(number, softmax(logits, 0.8), token);
        judge(&[written(vec![chosen; 30])])
    };
    for number in (1..1_000).map(|place| f64::from(place) / 1_000.0) {
        for [a, b, c] in LOGITS {
            for token in 0..3 {
                let here = score(number, [a, b, c], token);
                // More than two machines differ (RFC-0006 §5), and always in one direction.
                let there = score(number, [a, b + 2e-4, c], token);
                assert!(
                    scores_agree(&here, &there),
                    "{number} {token} {here:?} {there:?}"
                );
            }
        }
    }
}

/// Next to 1, nothing is left of such a range in float32 on one machine, and twice its
/// width on another. A Mac and a GB10 reported these sums about the same token.
#[test]
fn an_unlikely_token_has_the_same_range_everywhere() {
    let number = 3.0 / 2_f64.powi(24);
    let score = |below, above| {
        let mut chosen = copy(1, 1, 40);
        chosen.push([number, below, 1e-7, above]);
        judge(&[written(chosen)])
    };
    let (here, there) = (score(0.0, 0.999_999_88), score(3.2e-8, 1.0));
    assert!(scores_agree(&here, &there), "{here:?} {there:?}");
    // The number chose it, however unlikely that was.
    assert!(here[0].foreign < 0.0);
}

#[test]
fn no_report_breaks_the_sum() {
    let shares = [-0.0, 0.0, 1e-30, 0.5, 1.0, 1.000_000_1];
    for number in [f64::MIN_POSITIVE, 1e-7, 0.5, 1.0 - 1e-7, 1.0] {
        for (below, itself, above) in shares
            .iter()
            .flat_map(|below| shares.iter().map(move |itself| (below, itself)))
            .flat_map(|(below, itself)| shares.iter().map(move |above| (*below, *itself, *above)))
        {
            let score = foreign(vec![[number, below, itself, above]; 10_000]);
            assert!(score.is_finite(), "{number} {below} {itself} {above}");
            // What a token can prove is limited.
            let most = 10_000.0 * 32.0_f64.ln();
            assert!(score < most, "{number} {below} {itself} {above}");
        }
    }
}

#[test]
fn greedy_text_is_not_blamed_for_being_likely() {
    assert_eq!(scoring_temperature(&params(0.0)), 0.2);
    assert_eq!(scoring_temperature(&params(0.8)), 0.8);
    assert_eq!(score_at(0.0, -3.0, 40.0), -3.0);
    assert!(score_at(0.2, -3.0, 40.0) > 38.0);
    // Nothing was left to chance, so the numbers do not matter.
    let text = [written(copy(1, 0, 100))];
    assert_eq!(judge_at(0.0, &text)[0].foreign, 0.0);
    assert!(judge_at(0.2, &text)[0].foreign > 10.0);
}

#[test]
fn what_the_model_cannot_write_does_not_fit() {
    let judge = |found| scores(&[found], &params(0.8));
    assert!(!fits_model(&judge(None)));
    assert!(fits_model(&judge(Some(found(-1.0, -1.0)))));
}

/// Where the text comes from does not matter: another rollout, another shard, another
/// job, or a public dataset. The model wrote it, but its numbers were others.
#[test]
fn a_copy_does_not_fit_the_numbers() {
    let honest: Vec<_> = (0..132).map(|text| written(copy(text, text, 40))).collect();
    let honest = judge(&honest);
    assert!(fits_model(&honest));
    assert!(honest.iter().all(|score| score.foreign < 1.0));

    let shard = |copies: usize| {
        let mut scores = honest.clone();
        for (text, score) in scores.iter_mut().enumerate().take(copies) {
            *score = judge(&[written(copy(text + 1_000, text, 40))])[0];
        }
        fits_model(&scores)
    };
    assert!(shard(0));
    assert!(!shard(132));
    assert!(!shard(4));
}

#[test]
fn a_copy_is_found_wherever_it_begins() {
    let (own, copied) = (copy(1, 1, 400), copy(2, 1, 400));
    let mixed = |copied_in: std::ops::Range<usize>| {
        let mut text = own.clone();
        text[copied_in.clone()].copy_from_slice(&copied[copied_in]);
        foreign(text)
    };
    assert!(mixed(0..0) < 0.0);
    for start in [0, 100, 300, 340] {
        let score = mixed(start..start + 60);
        assert!(score > 10.0, "{start} {score}");
    }
}

/// The rest of each text would have been most of the work.
#[test]
fn no_text_ends_before_its_number_says_so() {
    let shard = |early: usize, likely: f64| {
        let texts = (0..132).map(|text| {
            let mut chosen = copy(text, text, 60);
            if text < early {
                // The tokens that end a text have the last places of the vocabulary.
                let number = chosen[10][0];
                chosen[10] = [number, 1.0 - likely, likely, 0.0];
                chosen.truncate(11);
            }
            written(chosen)
        });
        fits_model(&judge(&texts.collect::<Vec<_>>()))
    };
    assert!(shard(0, 0.0));
    for likely in [1e-6, 1e-3, 0.1] {
        assert!(!shard(132, likely), "{likely}");
        assert!(!shard(6, likely), "{likely}");
    }
    // One may have gone wrong.
    assert!(shard(1, 1e-6));
}

/// A single token can be enough to change an answer, or to make it a short one.
#[test]
fn a_nudge_in_each_text_is_noticed() {
    let shard = |place: usize, by: f64| {
        let texts = (0..132).map(|text| {
            let mut chosen = copy(text, text, 60);
            let (number, chances) = (chosen[place][0], chances(place));
            // What another number would have chosen, this far away.
            let moved = (number + by).rem_euclid(1.0);
            chosen[place] = report(number, chances, choose(moved, chances));
            written(chosen)
        });
        fits_model(&judge(&texts.collect::<Vec<_>>()))
    };
    for place in [0, 1, 5, 21, 49] {
        assert!(shard(place, 0.0), "{place}");
        assert!(shard(place, 0.01), "{place}");
        assert!(!shard(place, 0.5), "{place}");
    }
}

/// Every second token was chosen again, by the right numbers.
#[test]
fn a_repaired_copy_is_still_a_copy() {
    let (own, copied) = (copy(1, 1, 400), copy(2, 1, 400));
    let repaired = (0..400).map(|step| {
        if step % 2 == 0 {
            copied[step]
        } else {
            own[step]
        }
    });
    assert!(foreign(repaired.collect()) > 50.0);
}

/// If the model is all but certain, a copy is what it would have written.
#[test]
fn an_answer_without_choice_is_no_copy() {
    let shard = |certain: f64| {
        let texts = numbers(0).take(132).map(|number| {
            // Whoever hands in the usual answer did not look at the number.
            written(vec![report(number, [certain, 0.0, 1.0 - certain], 0)])
        });
        fits_model(&judge(&texts.collect::<Vec<_>>()))
    };
    assert!(shard(0.99));
    assert!(!shard(0.6));
}

#[test]
fn a_few_invented_texts_stand_out_from_many_honest_ones() {
    let shard = |invented: &[f64]| {
        let mut scores = vec![-4.0; 132];
        scores[..invented.len()].copy_from_slice(invented);
        fits(&scores)
    };
    assert!(shard(&[]));
    // Measured: single honest completions reach about 2.
    assert!(shard(&[2.0; 13]));
    assert!(!shard(&[13.0; 4]));
    assert!(!shard(&[24.0]));
    assert!(!shard(&[1_000.0]));
    // Many slightly odd ones add up.
    assert!(!fits(&[3.0; 132]));
    assert!(fits(&[0.0; 10_000]));
}

#[test]
fn the_limit_is_one_in_a_million() {
    // Both numbers share it, and a single completion counts 1/32.
    let limit = (2e6 * 32.0_f64 - 31.0).ln();
    assert!(fits(&[limit - 1e-6]));
    assert!(!fits(&[limit + 1e-6]));
}

#[test]
fn two_scorers_agree_only_if_every_score_does() {
    let agree = |a: &[f64], b: &[f64]| {
        let scores = |numbers: &[f64], other: usize| -> Vec<_> {
            let score = |&number: &f64| {
                let mut score = [7.0; 2];
                score[1 - other] = number;
                Score::from(score)
            };
            numbers.iter().map(score).collect()
        };
        let [first, second] =
            [0, 1].map(|other| scores_agree(&scores(a, other), &scores(b, other)));
        assert_eq!(first, second);
        first
    };
    let scores = [-4.0, 1.5, 200.0];
    assert!(agree(&scores, &[-4.04, 1.46, 201.9]));
    assert!(!agree(&scores, &[-4.0, 1.56, 200.0]));
    assert!(!agree(&scores, &[-4.0, 1.5, 202.1]));
    assert!(!agree(&scores, &scores[..2]));
    assert!(!agree(&[f64::NAN], &[f64::NAN]));
}

#[test]
fn evidence_uses_the_same_boundary_as_the_verdict() {
    use hearth_core::likelihood::{evidence, evidence_limit};

    assert!((evidence_limit() - 14.5086577385).abs() < 1e-9);
    let boundary = (32.0 * evidence_limit().exp() - 31.0).ln();
    for delta in [-1e-7, 1e-7] {
        let x = boundary + delta;
        for both in [[x, 0.0], [0.0, x]] {
            let one = [Score::from(both)];
            assert_eq!(evidence(&one) <= evidence_limit(), delta < 0.0);
            assert_eq!(fits_model(&one), delta < 0.0);
        }
    }
    let impossible = [Score::from([1_000.0, -1_000.0])];
    assert!((evidence(&impossible) - (1_000.0 - 32.0_f64.ln())).abs() < 1e-9);
}

#[test]
fn the_strongest_sample_matches_an_exhaustive_search() {
    use hearth_core::likelihood::{evidence, strongest_evidence};

    let all = [
        [10.0, -4.0],
        [-8.0, 9.0],
        [0.0, 9.0],
        [3.0, 3.0],
        [3.0, 3.0],
    ]
    .map(Score::from);
    for count in 0..=all.len() {
        let mut best = f64::NEG_INFINITY;
        for mask in 0u32..1 << all.len() {
            if mask.count_ones() as usize == count {
                let sample: Vec<_> = all
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &score)| (mask & (1 << i) != 0).then_some(score))
                    .collect();
                best = best.max(evidence(&sample));
            }
        }
        assert!((strongest_evidence(&all, count) - best).abs() < 1e-9);
    }
}
