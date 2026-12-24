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

/// A text that repeats nothing.
fn found(hotter: f64, colder: f64) -> Likelihood {
    Likelihood {
        ahead: vec![[1.0; 2]; 50],
        hotter,
        colder,
    }
}

/// How far both copyists are ahead of a model that chooses what they copied with
/// these probabilities, given as logarithms.
fn copy(logs: &[f64]) -> Vec<[f64; 2]> {
    logs.iter().map(|log| [(-log).exp(); 2]).collect()
}

/// A text about which the temperatures say nothing.
fn written(ahead: Vec<[f64; 2]>) -> Likelihood {
    Likelihood {
        ahead,
        hotter: 0.0,
        colder: 0.0,
    }
}

/// Scores of texts that were written at temperature 0.8.
fn judge(texts: &[Likelihood]) -> Vec<Score> {
    judge_at(0.8, texts)
}

fn judge_at(temperature: f64, texts: &[Likelihood]) -> Vec<Score> {
    let texts: Vec<_> = texts.iter().cloned().map(Some).collect();
    scores(&texts, &params(temperature))
}

fn copied(ahead: Vec<[f64; 2]>) -> f64 {
    judge(&[written(ahead)])[0].copied
}

/// The score of a text that repeats nothing.
fn score_at(temperature: f64, hotter: f64, colder: f64) -> f64 {
    let score = judge_at(temperature, &[found(hotter, colder)])[0];
    assert_eq!(score.copied, 0.0);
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

/// A model with few tokens, for which every text can be tried. One copyist guesses
/// from what followed before. The other reads one text, in which each token could be
/// cut in two ways.
#[test]
fn the_mean_ratio_of_honest_texts_is_one() {
    let logs = |temperature: f64, step: usize| {
        let logits = [[0.0, 1.0, 3.0], [2.0, 2.0, -1.0], [0.5, 0.0, 0.0]][step % 3];
        let weights = logits.map(|logit: f64| (logit / temperature).exp());
        let sum: f64 = weights.iter().sum();
        weights.map(|weight| (weight / sum).ln())
    };
    let steps = 6;
    let (mut temperature, mut copied, mut highest) = (0.0, 0.0, 0.0);
    for text in 0..3_usize.pow(steps) {
        let token = |step: usize| text / 3_usize.pow(step as u32) % 3;
        let total = |temperature: f64| -> f64 {
            let log = |step| logs(temperature, step)[token(step)];
            (0..steps as usize).map(log).sum()
        };
        let mut lost_at = None;
        let mut read = |step: usize| {
            // It finds its place again two tokens after it was wrong.
            if lost_at.is_some_and(|lost| step <= lost + 2) {
                return 1.0;
            }
            let repeating = [step % 3, (step + 1) % 3];
            if !repeating.contains(&token(step)) {
                lost_at = Some(step);
                return 0.0;
            }
            let probability = |token: usize| logs(0.8, step)[token].exp();
            1.0 / repeating.map(probability).iter().sum::<f64>()
        };
        let guessed =
            |step: usize| [0.7, 0.3, 0.0][token(step)] / logs(0.8, step)[token(step)].exp();
        let mut ahead = Vec::new();
        for step in 0..steps as usize {
            ahead.push([guessed(step), read(step)]);
        }
        let score = judge(&[Likelihood {
            ahead,
            hotter: total(0.8 * 4.0 / 3.0) - total(0.8),
            colder: total(0.8 * 4.0 / 5.0) - total(0.8),
        }])[0];
        let probability = total(0.8).exp();
        temperature += probability * score.temperature.exp();
        copied += probability * score.copied.exp();
        highest = f64::max(highest, score.copied);
    }
    assert!((temperature - 1.0).abs() < 1e-12, "{temperature}");
    assert!((copied - 1.0).abs() < 1e-12, "{copied}");
    assert!(highest > 1.0, "no text looked like a copy: {highest}");
}

/// Every scorer has to arrive at the same number. This one comes from a second
/// implementation of RFC-0006 §2.2, in Python.
#[test]
fn copies_are_weighed_as_the_rfc_says() {
    let guessed = [
        1.0, 1.0, 0.25, 0.0, 1.0, 1.0, 1.0, 2.25, 40.0, 1.5, 0.5, 1.0, 1.0, 0.0, 1_000.0, 1.01,
    ];
    let read = [
        1.0, 1.0, 3.5, 0.0, 1.0, 1.0, 1.0, 2.25, 0.0, 1.5, 0.0, 1.0, 1.0, 7.25, 1_000.0, 1.01,
    ];
    let ahead = guessed.into_iter().zip(read).map(|(a, b)| [a, b]);
    let copied = copied(ahead.collect());
    assert!((copied - 6.347_917_387_9).abs() < 1e-9, "{copied}");
}

#[test]
fn greedy_text_is_not_blamed_for_being_likely() {
    assert_eq!(scoring_temperature(&params(0.0)), 0.2);
    assert_eq!(scoring_temperature(&params(0.8)), 0.8);
    assert_eq!(score_at(0.0, -3.0, 40.0), -3.0);
    assert!(score_at(0.2, -3.0, 40.0) > 38.0);
}

#[test]
fn what_the_model_cannot_write_does_not_fit() {
    let judge = |found| scores(&[found], &params(0.8));
    assert!(!fits_model(&judge(None)));
    assert!(fits_model(&judge(Some(found(-1.0, -1.0)))));
}

/// How likely `Qwen2.5-0.5B-Instruct-4bit` was to answer a question from GSM-Hard
/// with "I'm sorry, but I can't assist with that."
const SORRY: [f64; 13] = [
    -8.58, -0.51, -0.17, -0.14, -0.22, -0.06, -1.93, 0.0, -1.48, 0.0, -0.3, -0.62, -1.51,
];

#[test]
fn a_stock_phrase_does_not_pass_for_many_answers() {
    // In a shard of 132 texts, so many repeat it.
    let shard = |copies: usize| {
        let text = |index| match index {
            index if index < copies => written(copy(&SORRY)),
            _ => written(vec![[1.0; 2]; 13]),
        };
        judge(&(0..132).map(text).collect::<Vec<_>>())
    };
    assert!(!fits_model(&shard(131)));
    assert!(!fits_model(&shard(12)), "a tenth");
    // The phrase itself is not the problem, and neither is that it is unlikely.
    assert!(fits_model(&shard(0)));
    assert!(fits_model(&shard(1)));
}

/// How likely the same model was to say so instead of a poem in Japanese. Only the
/// first word surprises it.
const SORRY_NO_POEM: [f64; 13] = [
    -9.93, -0.14, -0.09, -0.06, -0.12, -0.01, -0.38, 0.0, -0.22, 0.0, -0.05, -0.04, -0.37,
];

/// If an honest answer comes before each stock phrase, nobody can read on from there to
/// the first word.
#[test]
fn stock_phrases_are_found_if_they_take_turns_with_honest_answers() {
    let shard = |share: f64| {
        let mut phrase = copy(&SORRY_NO_POEM);
        phrase[0] = [phrase[0][0] * share, 0.0];
        let honest = written([[0.0; 2]].into_iter().chain([[1.0; 2]; 50]).collect());
        judge(&vec![[honest, written(phrase)]; 66].concat())
    };
    assert!(!fits_model(&shard(0.5)));
    // Without a copyist who guesses, nobody would notice.
    assert!(fits_model(&shard(0.0)));
}

#[test]
fn a_phrase_is_recognized_in_other_company() {
    // Each answer goes on with words that only it has, before or after the phrase.
    let own = vec![[1.0; 2]; 200];
    for ahead in [[own.clone(), copy(&SORRY)], [copy(&SORRY), own]] {
        assert!(!fits_model(&judge(&vec![written(ahead.concat()); 132])));
    }
}

/// One honest answer costs a quarter of the four that the job asks for.
#[test]
fn an_answer_cannot_be_handed_in_twice() {
    let answer = |changed: usize| {
        let ahead = |place: usize| match place % 30 {
            0 if changed > place / 30 => [0.0; 2],
            // It takes a few tokens until the copyists find their place again.
            1..4 if changed > place / 30 => [1.0; 2],
            _ => [1.0_f64.exp(); 2],
        };
        let mut shard = vec![found(-4.0, -4.0); 12];
        shard.push(written((0..300).map(ahead).collect()));
        judge(&shard)
    };
    assert!(!fits_model(&answer(0)));
    // Changing a word here and there does not help.
    assert!(!fits_model(&answer(10)));
}

/// What a model says when asked for yes or no, with measured probabilities. Three
/// answers in five are "Yes", and one copyist expects that each time.
#[test]
fn a_model_may_give_the_same_answer_again() {
    let shard = |yes: f64| {
        let ahead = |share: f64, log: f64, read: f64| [share / log.exp(), read / log.exp()];
        let text = |index: usize| match index % 5 {
            0..3 => written([vec![ahead(0.6, yes, 1.0)], copy(&[-0.18, -0.26])].concat()),
            _ => written([vec![ahead(0.4, -0.9, 0.0)], copy(&[-0.18, -0.26])].concat()),
        };
        judge(&(0..132).map(text).collect::<Vec<_>>())
    };
    assert!(fits_model(&shard(-0.54)));
    // Only if the model had to be asked.
    assert!(!fits_model(&shard(-3.0)));
}

/// At temperature 0, all rollouts of a prompt are the same.
#[test]
fn greedy_texts_may_repeat_each_other() {
    let texts = vec![written(copy(&SORRY)); 132];
    assert!(fits_model(&judge_at(0.0, &texts)));
    assert!(!fits_model(&judge_at(0.2, &texts)));
}

/// Real refusals of the model fit questions of the same kind, one by one. The words
/// that the model rarely chooses give away that it did not choose them again.
#[test]
fn a_copy_counts_by_how_unlikely_it_is() {
    let refusal = |rare: f64| copied(copy(&[-0.1, -0.1, rare, -0.1, -0.1, -0.1]));
    assert!(refusal(-0.1) < 1.0);
    assert!((refusal(-14.0) - refusal(-9.0) - 5.0).abs() < 0.01);
    // However many unlikely words there are, the sum does not break.
    let garbage = copied(vec![[1e30; 2]; 100_000]);
    assert!(garbage > 6e6 && garbage.is_finite());
}

/// One word again and again, but another word in each completion.
#[test]
fn a_loop_that_surprises_the_model_is_a_copy() {
    let shard = |logs: &[f64], rest: f64| {
        let logs = [logs, &[rest; 400]].concat();
        judge(&vec![written(copy(&logs)); 132])
    };
    // What `Qwen2.5-0.5B-Instruct-4bit` thought of such a text after ten bytes.
    let measured = [
        -0.37, -0.15, -0.29, -1.44, -0.25, -0.18, -0.16, -0.1, -0.07, -0.08, -0.1, -0.11, -0.12,
        -0.13, -0.15, -0.14, -0.12, -0.09, -0.07, -0.06, -0.05, -0.05,
    ];
    assert!(!fits_model(&shard(&measured, -0.005)));
    // Small models do write loops, but then they are sure of what comes next.
    assert!(fits_model(&shard(&[-0.1; 8], -0.002)));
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
