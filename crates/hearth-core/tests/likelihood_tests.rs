//! Rules of RFC-0006 §2 for telling who wrote a text.

use hearth_core::{
    Completion, FinishReason, GenerationParams, Likelihood, MIN_MAX_TOKENS, Score, fits_model,
    scores, scores_agree, scoring_temperature,
};

fn params(temperature: f64) -> GenerationParams {
    GenerationParams {
        temperature,
        max_tokens: 100,
        ..GenerationParams::default()
    }
}

fn completion(finish_reason: FinishReason) -> Completion {
    Completion {
        text: String::new(),
        finish_reason,
    }
}

/// A text whose tokens nobody else writes.
fn found(tokens: usize, hotter: f64, colder: f64) -> Likelihood {
    Likelihood {
        tokens: (0..tokens as u32).map(|token| (token, -1.0)).collect(),
        hotter,
        colder,
    }
}

/// The score of a text that has nothing in common with others.
fn score(found: Likelihood, reason: FinishReason, params: &GenerationParams) -> f64 {
    let score = scores(&[Some(found)], &[completion(reason)], params)[0];
    assert_eq!(score.copied, 0.0);
    score.temperature
}

fn stopped(hotter: f64, colder: f64) -> f64 {
    score(found(50, hotter, colder), FinishReason::Stop, &params(0.8))
}

/// Scores of texts that end by themselves, written at temperature 0.8.
fn judge(texts: &[Likelihood]) -> Vec<Score> {
    judge_at(0.8, texts)
}

fn judge_at(temperature: f64, texts: &[Likelihood]) -> Vec<Score> {
    let texts: Vec<_> = texts.iter().cloned().map(Some).collect();
    let completions = vec![completion(FinishReason::Stop); texts.len()];
    scores(&texts, &completions, &params(temperature))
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
    let expected = f64::midpoint(2.0_f64.exp(), (-1.0_f64).exp()).ln();
    assert!((stopped(2.0, -1.0) - expected).abs() < 1e-12);
    assert!((stopped(-1.0, 2.0) - expected).abs() < 1e-12);
    // Neither side overflows or vanishes, however long the text is.
    assert!((stopped(5_000.0, -9_000.0) - (5_000.0 - 2.0_f64.ln())).abs() < 1e-9);
    assert!((stopped(-5_000.0, -5_000.0) + 5_000.0).abs() < 1e-9);
}

/// Otherwise a scorer who ran nothing could send what every long text gets.
#[test]
fn long_texts_do_not_all_get_the_same_score() {
    let score = |hotter, colder| judge(&[found(50, hotter, colder)]);
    assert!(!scores_agree(&score(-31.0, -22.0), &score(-33.0, -24.0)));
    assert!(!scores_agree(&score(-31.0, -22.0), &score(-300.0, -250.0)));
    assert!(scores_agree(&score(-31.0, -22.0), &score(-31.0, -22.001)));
}

/// A model with few tokens, for which every pair of texts can be tried. The second
/// is compared with the first, and it often repeats a part of it.
#[test]
fn the_mean_ratio_of_honest_texts_is_one() {
    let logs = |temperature: f64, step: usize| {
        let logits = [[0.0, 1.0, 3.0], [2.0, 2.0, -1.0], [0.5, 0.0, 0.0]][step];
        let weights = logits.map(|logit: f64| (logit / temperature).exp());
        let sum: f64 = weights.iter().sum();
        weights.map(|weight| (weight / sum).ln())
    };
    let write = |temperature: f64, text: usize| -> Vec<(u32, f64)> {
        let token = |step: usize| text / 3_usize.pow(step as u32) % 3;
        (0..3)
            .map(|step| (token(step) as u32, logs(temperature, step)[token(step)]))
            .collect()
    };
    let total = |tokens: &[(u32, f64)]| tokens.iter().map(|(_, log)| log).sum::<f64>();
    let texts: Vec<_> = (0..27)
        .map(|text| {
            let honest = total(&write(0.8, text));
            Likelihood {
                tokens: write(0.8, text),
                hotter: total(&write(0.8 * 4.0 / 3.0, text)) - honest,
                colder: total(&write(0.8 * 4.0 / 5.0, text)) - honest,
            }
        })
        .collect();
    let (mut temperature, mut copied, mut highest) = (0.0, 0.0, 0.0);
    for a in &texts {
        for b in &texts {
            let probability = (total(&a.tokens) + total(&b.tokens)).exp();
            let score = judge(&[a.clone(), b.clone()])[1];
            temperature += probability * score.temperature.exp();
            copied += probability * score.copied.exp();
            highest = f64::max(highest, score.copied);
        }
    }
    assert!((temperature - 1.0).abs() < 1e-12, "{temperature}");
    assert!((copied - 1.0).abs() < 1e-12, "{copied}");
    assert!(highest > 1.0, "no text looked like a copy: {highest}");
}

#[test]
fn greedy_text_is_not_blamed_for_being_likely() {
    assert_eq!(scoring_temperature(&params(0.0)), 0.2);
    assert_eq!(scoring_temperature(&params(0.8)), 0.8);
    let likely = || found(50, -3.0, 40.0);
    let judge = |temperature| score(likely(), FinishReason::Stop, &params(temperature));
    assert_eq!(judge(0.0), -3.0);
    assert!(judge(0.2) > 38.0);
}

#[test]
fn a_text_cannot_blame_the_limit_for_ending_early() {
    let judge = |tokens, reason| score(found(tokens, -9.0, -9.0), reason, &params(0.8));
    // Splitting the text into tokens again may give a few more or fewer.
    for tokens in [86, 100, 114] {
        assert!(judge(tokens, FinishReason::Length) < 0.0, "{tokens}");
    }
    for tokens in [0, 85] {
        assert!(!fits(&[judge(tokens, FinishReason::Length)]));
        assert!(judge(tokens, FinishReason::Stop) < 0.0);
    }
}

#[test]
fn what_the_model_cannot_write_does_not_fit() {
    let judge = |found| scores(&[found], &[completion(FinishReason::Stop)], &params(0.8));
    assert!(!fits_model(&judge(None)));
    assert!(fits_model(&judge(Some(found(3, -1.0, -1.0)))));
}

/// Otherwise two honest scorers could disagree about the texts after it.
#[test]
fn nothing_is_compared_with_a_text_that_was_ruled_out() {
    let text = || found(50, -9.0, -9.0);
    let second = |first| {
        let completions = [completion(first), completion(FinishReason::Stop)];
        scores(&[Some(text()), Some(text())], &completions, &params(0.8))[1]
    };
    assert_eq!(second(FinishReason::Length).copied, 0.0);
    assert!(second(FinishReason::Stop).copied > 10.0);
}

/// "I'm sorry, but I can't assist with that." as an answer to a question from
/// GSM-Hard, and how likely `Qwen2.5-0.5B-Instruct-4bit` was to write it.
fn sorry() -> Likelihood {
    let tokens = [
        40, 2776, 14589, 11, 714, 358, 646, 944, 7789, 448, 429, 13, 151_645,
    ];
    let logs = [
        -8.58, -0.51, -0.17, -0.14, -0.22, -0.06, -1.93, 0.0, -1.48, 0.0, -0.3, -0.62, -1.51,
    ];
    Likelihood {
        tokens: tokens.into_iter().zip(logs).collect(),
        hotter: 0.25,
        colder: -1.52,
    }
}

/// The text with other tokens in place of its own, equally likely.
fn reworded(text: &Likelihood, version: u32) -> Likelihood {
    let reword = |&(token, log): &(u32, f64)| (token + version * 200_000, log);
    Likelihood {
        tokens: text.tokens.iter().map(reword).collect(),
        ..*text
    }
}

#[test]
fn a_stock_phrase_does_not_pass_for_many_answers() {
    let shard = |phrases: usize, all: usize| {
        let text = |index: usize| match index {
            index if index % (all / phrases) == 0 => sorry(),
            index => reworded(&sorry(), index as u32),
        };
        (0..all).map(text).collect::<Vec<_>>()
    };
    assert!(!fits_model(&judge(&shard(132, 132))));
    assert!(!fits_model(&judge(&shard(12, 132))), "a tenth");
    // The phrase itself is not the problem, and neither is that it is unlikely.
    assert!(fits_model(&judge(&shard(1, 132))));
    assert!(fits_model(&judge(&[sorry(), sorry()])));
}

#[test]
fn a_phrase_is_recognized_in_other_company() {
    // Each answer goes on with words that only it has, before or after the phrase.
    let answer = |index: u32, before: bool, phrase: Likelihood| {
        let own = (0..20).map(|word| (1_000_000 + index * 100 + word, -0.7));
        let tokens = match before {
            true => own.chain(phrase.tokens).collect(),
            false => phrase.tokens.into_iter().chain(own).collect(),
        };
        Likelihood {
            tokens,
            hotter: -1.0,
            colder: -1.0,
        }
    };
    for before in [true, false] {
        let same: Vec<_> = (0..132).map(|i| answer(i, before, sorry())).collect();
        assert!(!fits_model(&judge(&same)));
        let other: Vec<_> = (0..132)
            .map(|i| answer(i, before, reworded(&sorry(), i + 1)))
            .collect();
        assert!(fits_model(&judge(&other)));
    }
}

/// One honest answer costs a quarter of the four that the job asks for.
#[test]
fn an_answer_cannot_be_handed_in_twice() {
    // Only 16 words, so that one of them says little about what comes next.
    let answer = |index: u32, changed: usize| {
        let mut state = index;
        let words = (0..300).map(|place| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let word = state >> 28;
            match place % 30 {
                0 if changed > place / 30 => (word ^ 1, -1.0),
                _ => (word, -1.0),
            }
        });
        Likelihood {
            tokens: words.collect(),
            hotter: -4.0,
            colder: -4.0,
        }
    };
    let shard = |last| {
        let texts = (0..12).map(|index| answer(index, 0)).chain([last]);
        judge(&texts.collect::<Vec<_>>())
    };
    assert!(fits_model(&shard(answer(12, 0))));
    assert!(!fits_model(&shard(answer(7, 0))));
    // Changing a word here and there does not help.
    assert!(!fits_model(&shard(answer(7, 10))));
}

/// What a model says when asked for yes or no, with measured probabilities.
#[test]
fn a_model_may_give_the_same_answer_again() {
    let answer = |word: u32, logs: [f64; 3]| Likelihood {
        tokens: [word, 13, 151_645].into_iter().zip(logs).collect(),
        hotter: 0.0,
        colder: 0.0,
    };
    let yes = answer(9454, [-0.54, -0.18, -0.26]);
    let no = answer(2753, [-0.87, -0.18, -0.26]);
    let shard: Vec<_> = (0..132)
        .map(|index| if index % 12 < 7 { &yes } else { &no }.clone())
        .collect();
    assert!(fits_model(&judge(&shard)));
    // Only if the model had to be asked.
    let unlikely = answer(9454, [-3.0, -0.18, -0.26]);
    assert!(!fits_model(&judge(&vec![unlikely; 132])));
}

/// At temperature 0, all rollouts of a prompt are the same.
#[test]
fn greedy_texts_may_repeat_each_other() {
    let texts = vec![sorry(); 132];
    assert!(fits_model(&judge_at(0.0, &texts)));
    assert!(!fits_model(&judge_at(0.2, &texts)));
}

/// Measured: read again, a text of three tokens looked `e^12` times less likely than
/// it was, because it was split into others than the model had chosen.
#[test]
fn an_odd_split_of_a_repeated_text_is_no_proof() {
    let word = |log| Likelihood {
        tokens: vec![(1, log), (2, -0.1), (151_645, -0.1)],
        hotter: 0.0,
        colder: 0.0,
    };
    let shard = |odd: usize| {
        let mut texts = vec![word(-0.1); 132];
        texts[132 - odd..].fill(word(-13.0));
        fits_model(&judge(&texts))
    };
    assert!(shard(4));
    assert!(!shard(20));
}

/// A model that repeats itself may do so in tokens that nobody expects.
#[test]
fn repetition_within_a_text_is_no_copy() {
    let phrase = |start: u32| (0..20 * 13).map(move |word| (start + word % 13, -1.0));
    let text = |start| Likelihood {
        tokens: phrase(start).collect(),
        hotter: -2.0,
        colder: -2.0,
    };
    assert_eq!(judge(&[text(0)])[0].copied, 0.0);
    assert!(judge(&[text(100), text(0)])[1].copied <= 0.0);
    assert!(judge(&[text(0), text(0)])[1].copied > 100.0);
}

/// The rollouts of a prompt can be far apart if they are long.
#[test]
fn a_copy_is_noticed_however_far_back_the_original_is() {
    let text = |index: u32| Likelihood {
        tokens: (0..100_000)
            .map(|word| (index * 1_000_000 + word, -0.1))
            .collect(),
        hotter: -9.0,
        colder: -9.0,
    };
    assert!(fits_model(&judge(&[1, 2, 3, 4].map(text))));
    assert!(!fits_model(&judge(&[1, 2, 3, 1].map(text))));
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

/// Whoever hands in nothing says that the limit cut it off.
#[test]
fn nothing_is_too_short_for_any_limit_that_a_job_may_have() {
    let nothing = |max_tokens: u32| {
        let limited = GenerationParams {
            max_tokens,
            ..params(0.8)
        };
        fits(&[score(found(0, 0.0, 0.0), FinishReason::Length, &limited); 100])
    };
    assert!((MIN_MAX_TOKENS..5_000).all(|limit| !nothing(limit)));
    assert!(nothing(4), "a shorter limit would let it pass");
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
