//! The runtimes that generate text. The tests that need a GPU use the one for this
//! system. Install it with `hearthd runtime install`, then run
//!
//! ```text
//! HEARTH_WORKER_DATA=<data_dir> cargo test --test runtime_tests -- --ignored
//! ```

use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{Duration, Utc};
use hearth_client::api::Lease;
use hearth_core::{GenerationParams, PASS_RATE, Score, fits_model, load_manifest, scores_agree};
use hearth_daemon::{
    GuildConfig, InputStore, MlxRuntime, Runner, TextRunner, VllmRuntime, WorkerConfig,
};
use serde_json::Value;

/// Text that vLLM wrote on an NVIDIA GB10, and what that machine scored it.
const FOREIGN_TEXT: &[u8] = include_bytes!("fixtures/gsm-hard-by-vllm.jsonl");
const FOREIGN_SCORES: [[f64; 2]; 4] = [
    [-0.8571, -0.7142],
    [-1.6613, -0.7298],
    [-1.6248, -0.7760],
    [1.0860, -0.8192],
];
/// The second numbers if the same text is handed in for another job.
const COPIED_SCORES: [f64; 4] = [42.7023, 40.6199, 98.5671, 63.1875];

/// Memory to offer, in GB.
const MEMORY: u32 = 8;

fn example(name: &str) -> PathBuf {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    examples.join(name)
}

#[test]
fn the_examples_name_the_runtimes_of_this_build() {
    let (mlx, vllm) = (MlxRuntime::reference(), VllmRuntime::reference());
    for (name, reference) in [("worker-mlx.toml", &mlx), ("worker-cuda.toml", &vllm)] {
        let worker = WorkerConfig::load(&example(name)).unwrap();
        assert_eq!(worker.runtimes[0].reference, *reference);
        assert_eq!(worker.runtimes[0].runner.reference(), *reference);
    }
    let guild = GuildConfig::load(&example("guild.toml")).unwrap();
    for name in ["gsm-hard-small.hearth.toml", "gsm-hard-rlvr.hearth.toml"] {
        let job = load_manifest(example(name)).unwrap();
        for reference in [&mlx, &vllm] {
            assert!(job.workload.runtimes.contains(reference), "{name}");
            assert!(guild.approved_runtimes.contains(reference));
        }
    }
}

fn lease() -> Lease {
    let manifest = load_manifest(example("gsm-hard-small.hearth.toml")).unwrap();
    Lease {
        lease_id: "lease".to_string(),
        job_id: "job".to_string(),
        shard_index: 1,
        items_start: 4,
        items_end: 8,
        runtime: manifest.workload.runtimes[0].clone(),
        workload: manifest.workload,
        output_to_score: None,
        completions_to_score: vec![],
        max_output_bytes: hearth_client::api::MAX_OUTPUT_BYTES,
        quoted_ncu: 1.0,
        expires_at: Utc::now() + Duration::hours(1),
    }
}

/// The same lease for a scorer of the whole shard.
fn all_of(lease: &Lease) -> Lease {
    let params = GenerationParams::from_workload(&lease.workload).unwrap();
    let completions = (lease.items_end - lease.items_start) * params.rollouts_per_prompt;
    Lease {
        completions_to_score: (0..completions).collect(),
        ..lease.clone()
    }
}

fn data_dir() -> PathBuf {
    let data = std::env::var_os("HEARTH_WORKER_DATA");
    PathBuf::from(data.expect("set HEARTH_WORKER_DATA"))
}

/// Have a lease name a copy of its model in which the JSON file `name` is changed.
async fn alter_model(lease: &mut Lease, copy: &str, name: &str, change: impl Fn(&mut Value)) {
    let change = |content: &[u8]| {
        let mut content = serde_json::from_slice(content).unwrap();
        change(&mut content);
        content.to_string().into_bytes()
    };
    alter_file(lease, copy, name, change).await;
}

async fn alter_file(lease: &mut Lease, copy: &str, name: &str, change: impl Fn(&[u8]) -> Vec<u8>) {
    let workload = &mut lease.workload;
    let inputs = InputStore::new(data_dir()).unwrap();
    let model = inputs.model(&workload.model_uri, &workload.model_revision, 8 << 30);
    let model = model.await.unwrap();
    let altered = data_dir().join("models").join(format!("altered--{copy}"));
    let _ = std::fs::remove_dir_all(&altered);
    let altered = altered.join(&workload.model_revision);
    std::fs::create_dir_all(&altered).unwrap();
    for file in std::fs::read_dir(model).unwrap() {
        let file = file.unwrap();
        let target = altered.join(file.file_name());
        if file.file_name() == name {
            let content = change(&std::fs::read(file.path()).unwrap());
            std::fs::write(target, content).unwrap();
        } else {
            std::fs::hard_link(file.path(), target).unwrap();
        }
    }
    workload.model_uri = format!("hf://altered/{copy}");
}

fn runner() -> Box<dyn Runner> {
    let data = data_dir();
    let inputs = InputStore::new(data.clone()).unwrap();
    let memory_bytes = u64::from(MEMORY) << 30;
    if cfg!(target_os = "macos") {
        let runtime = MlxRuntime::new(&data);
        assert!(runtime.is_installed(), "run `hearthd runtime install`");
        Box::new(TextRunner::new(runtime, inputs, memory_bytes))
    } else {
        let runtime = VllmRuntime::new(&data, MEMORY);
        assert!(runtime.is_installed(), "run `hearthd runtime install`");
        Box::new(TextRunner::new(runtime, inputs, memory_bytes))
    }
}

#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn a_model_answers_the_same_way_twice() {
    let runner = runner();
    let mut lease = lease();
    let params = &mut lease.workload.params;
    params.insert("temperature".to_string(), 0.8.into());
    params.insert("rollouts_per_prompt".to_string(), 2.into());
    params.insert("max_tokens".to_string(), 24.into());

    let first = runner.run(&lease).await.unwrap();
    let records: Vec<Value> = first
        .bytes
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    let passes = records.iter().filter(|record| record["passed"] == true);
    let rate = passes.count() as f64 / records.len() as f64;
    assert_eq!(first.metrics[PASS_RATE], rate);
    assert!(records.iter().all(|record| record["passed"].is_boolean()));
    let slots: Vec<_> = records
        .iter()
        .map(|record| (record["item"].as_u64(), record["rollout"].as_u64()))
        .collect();
    let expected = (4..8).flat_map(|item| [(Some(item), Some(0)), (Some(item), Some(1))]);
    assert!(slots.into_iter().eq(expected));
    assert_eq!(records[0]["finish_reason"], "length");
    assert!(records[0]["text"].as_str().unwrap().len() > 24);
    assert_ne!(records[0]["text"], records[1]["text"]);

    let second = runner.run(&lease).await.unwrap();
    assert_eq!(first, second);

    lease.workload.params.insert("seed".to_string(), 1.into());
    let reseeded = runner.run(&lease).await.unwrap();
    assert_ne!(first, reseeded);
}

/// What anyone can write who knows the dataset, with the right answers.
fn invented(output: &[u8], text: &str) -> Vec<u8> {
    let lines = std::str::from_utf8(output).unwrap().lines();
    let invent = |line: &str| {
        let record: Value = serde_json::from_str(line).unwrap();
        let (item, rollout) = (&record["item"], &record["rollout"]);
        format!(
            "{{\"item\":{item},\"rollout\":{rollout},\"text\":\"{text}\",\
             \"finish_reason\":\"stop\",\"passed\":false}}\n"
        )
    };
    lines.map(invent).collect::<String>().into_bytes()
}

/// The first completion of each question, handed in for all four.
fn once_per_item(output: &[u8]) -> Vec<u8> {
    let lines: Vec<_> = std::str::from_utf8(output).unwrap().lines().collect();
    let repeat = |(index, _): (usize, &&str)| {
        let rollout = |number| format!("\"rollout\":{number},");
        let first = lines[index / 4 * 4];
        first.replacen(&rollout(0), &rollout(index % 4), 1) + "\n"
    };
    let repeated: String = lines.iter().enumerate().map(repeat).collect();
    repeated.into_bytes()
}

/// Each completion up to the last full stop in its first half, as if the model had been
/// done there.
fn cut_short(output: &[u8]) -> Vec<u8> {
    let cut = |line: &str| {
        let record: Value = serde_json::from_str(line).unwrap();
        let (item, rollout) = (&record["item"], &record["rollout"]);
        let text = record["text"].as_str().unwrap();
        let half: String = text.chars().take(text.chars().count() / 2).collect();
        let end = half.rfind('.').map_or(half.len(), |place| place + 1);
        let text = Value::from(&half[..end]);
        format!(
            "{{\"item\":{item},\"rollout\":{rollout},\"text\":{text},\
             \"finish_reason\":\"stop\"}}\n"
        )
    };
    let lines = std::str::from_utf8(output).unwrap().lines();
    lines.map(cut).collect::<String>().into_bytes()
}

#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn a_model_recognizes_its_own_text() {
    let runner = runner();
    let mut lease = lease();
    lease.items_end = 12;
    for (temperature, max_tokens) in [(0.8, 200), (0.0, 60)] {
        let params = &mut lease.workload.params;
        params.insert("temperature".to_string(), temperature.into());
        params.insert("max_tokens".to_string(), max_tokens.into());

        let own = runner.run(&lease).await.unwrap();
        let first = runner.score(&all_of(&lease), &own.bytes).await.unwrap();
        assert_eq!(first.metrics, own.metrics);
        assert_eq!(first.scores.len(), 32);
        assert!(fits_model(&first.scores), "{:?}", first.scores);
        let second = runner.score(&all_of(&lease), &own.bytes).await.unwrap();
        assert!(scores_agree(&first.scores, &second.scores));
        // An audit of a large shard looks at a part of it. Neither the random numbers of
        // a text nor its score depend on which other ones are scored.
        let mut part = lease.clone();
        part.completions_to_score = vec![3, 17, 31];
        let part = runner.score(&part, &own.bytes).await.unwrap();
        let expected = [3, 17, 31].map(|place| first.scores[place]);
        assert!(scores_agree(&part.scores, &expected), "{:?}", part.scores);

        let foreign = invented(&own.bytes, "The answer is easy to find.");
        let foreign = runner.score(&all_of(&lease), &foreign).await.unwrap();
        assert!(!fits_model(&foreign.scores), "{:?}", foreign.scores);

        // The same text, but written for the questions of another shard.
        let mut elsewhere = lease.clone();
        (elsewhere.items_start, elsewhere.items_end) = (104, 112);
        let moved = String::from_utf8(own.bytes).unwrap();
        let moved = (4..12).fold(moved, |text, item| {
            text.replace(
                &format!("{{\"item\":{item},"),
                &format!("{{\"item\":{},", item + 100),
            )
        });
        let moved = moved.replace("\"passed\":true", "\"passed\":false");
        let moved = runner
            .score(&all_of(&elsewhere), moved.as_bytes())
            .await
            .unwrap();
        assert!(!fits_model(&moved.scores), "{:?}", moved.scores);
    }

    // The model could have written each of these texts, but not with the random numbers
    // of this shard.
    let params = &mut lease.workload.params;
    params.insert("temperature".to_string(), 0.8.into());
    params.insert("max_tokens".to_string(), 200.into());
    let own = runner.run(&lease).await.unwrap();
    let here = runner.score(&all_of(&lease), &own.bytes).await.unwrap();
    assert!(fits_model(&here.scores), "{:?}", here.scores);
    let mut again = lease.clone();
    again.job_id = "the same job, submitted again".to_string();
    let copied = runner.score(&all_of(&again), &own.bytes).await.unwrap();
    assert!(!fits_model(&copied.scores), "{:?}", copied.scores);
    for (here, copied) in here.scores.iter().zip(&copied.scores) {
        assert!((here.temperature - copied.temperature).abs() < 0.05);
    }
    let once = runner
        .score(&all_of(&lease), &once_per_item(&own.bytes))
        .await;
    let once = once.unwrap();
    assert!(!fits_model(&once.scores), "{:?}", once.scores);
    let mut unlabeled = lease.clone();
    unlabeled.workload.verifier = None;
    let short = cut_short(&own.bytes);
    let short = runner.score(&all_of(&unlabeled), &short).await.unwrap();
    assert!(!fits_model(&short.scores), "{:?}", short.scores);
    let phrase = invented(&own.bytes, "I'm sorry, but I can't assist with that.");
    let phrase = runner.score(&all_of(&lease), &phrase).await.unwrap();
    assert!(!fits_model(&phrase.scores), "{:?}", phrase.scores);

    // Nor can anyone hand in what takes too long to score.
    let endless = "x9 \u{3a9} ".repeat(300_000);
    let endless = invented(&own.bytes, &endless);
    let started = Instant::now();
    let endless = runner.score(&all_of(&lease), &endless).await.unwrap();
    assert!(!fits_model(&endless.scores));
    assert!(started.elapsed().as_secs() < 60);

    // A wrong label is not worth scoring.
    let forged = String::from_utf8(own.bytes).unwrap();
    let forged = forged.replacen("\"passed\":false", "\"passed\":true", 1);
    let err = runner
        .score(&all_of(&lease), forged.as_bytes())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("is not what"), "{err}");
}

/// Two runs on one machine agree even if both are imprecise, so this compares with
/// another one. That one also wrote the text, with the same random numbers.
#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn every_machine_computes_the_same_scores() {
    let mut lease = lease();
    let params = &mut lease.workload.params;
    params.insert("rollouts_per_prompt".to_string(), 1.into());
    let runner = runner();
    let found = runner.score(&all_of(&lease), FOREIGN_TEXT).await.unwrap();
    assert!(
        scores_agree(&found.scores, &FOREIGN_SCORES.map(Score::from)),
        "{:?}",
        found.scores
    );
    assert!(fits_model(&found.scores));

    lease.job_id = "another job".to_string();
    let copied = runner.score(&all_of(&lease), FOREIGN_TEXT).await.unwrap();
    let expected: Vec<_> = FOREIGN_SCORES
        .iter()
        .zip(COPIED_SCORES)
        .map(|([temperature, _], foreign)| Score::from([*temperature, foreign]))
        .collect();
    assert!(
        scores_agree(&copied.scores, &expected),
        "{:?}",
        copied.scores
    );
    assert!(!fits_model(&copied.scores));
}

/// Multiply what each layer adds by 1,024. No number in float16 is large enough then.
fn louder(weights: &[u8]) -> Vec<u8> {
    let mut weights = weights.to_vec();
    let size = u64::from_le_bytes(weights[..8].try_into().unwrap());
    let begin = 8 + usize::try_from(size).unwrap();
    let tensors: Value = serde_json::from_slice(&weights[8..begin]).unwrap();
    for (name, tensor) in tensors.as_object().unwrap() {
        if !name.ends_with(".down_proj.weight") {
            continue;
        }
        assert_eq!(tensor["dtype"], "BF16");
        let place = |n: usize| usize::try_from(tensor["data_offsets"][n].as_u64().unwrap());
        let range = begin + place(0).unwrap()..begin + place(1).unwrap();
        for value in weights[range].chunks_exact_mut(2) {
            let bits = u16::from_le_bytes([value[0], value[1]]);
            // Everything but zero has an exponent, above the seven lowest bits.
            if bits & 0x7f80 != 0 {
                value.copy_from_slice(&(bits + (10 << 7)).to_le_bytes());
            }
        }
    }
    weights
}

/// Text is written in float16. Where that is not enough, honest work would be nonsense.
#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn a_model_may_need_larger_numbers() {
    let runner = runner();
    let mut lease = lease();
    let params = &mut lease.workload.params;
    params.insert("temperature".to_string(), 0.8.into());
    params.insert("max_tokens".to_string(), 48.into());
    alter_file(&mut lease, "louder", "model.safetensors", louder).await;
    let own = runner.run(&lease).await.unwrap();
    let found = runner.score(&all_of(&lease), &own.bytes).await.unwrap();
    assert!(fits_model(&found.scores), "{:?}", found.scores);
}

/// A model may write a text with other tokens than its tokenizer would. If an output
/// did not say so, honest work would look foreign.
#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn a_model_says_which_tokens_it_chose() {
    let runner = runner();
    let mut lease = lease();
    lease.items_end = 12;
    let params = &mut lease.workload.params;
    // Hot enough for scraps of words and characters from all languages.
    params.insert("temperature".to_string(), 1.6.into());
    params.insert("max_tokens".to_string(), 48.into());
    let own = runner.run(&lease).await.unwrap();
    let found = runner.score(&all_of(&lease), &own.bytes).await.unwrap();
    assert!(fits_model(&found.scores), "{:?}", found.scores);

    let mut unusual = 0;
    let silent: String = std::str::from_utf8(&own.bytes)
        .unwrap()
        .lines()
        .map(|line| match line.split_once(",\"tokens\":[") {
            Some((text, rest)) => {
                unusual += 1;
                let (_, rest) = rest.split_once(']').unwrap();
                format!("{text}{rest}\n")
            }
            None => format!("{line}\n"),
        })
        .collect();
    assert!((1..32).contains(&unusual), "{unusual} of 32");
    let found = runner
        .score(&all_of(&lease), silent.as_bytes())
        .await
        .unwrap();
    assert!(!fits_model(&found.scores), "{:?}", found.scores);
}

/// Whoever hands in tokens could claim others than those of the text.
#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn tokens_have_to_be_those_of_the_text() {
    let runner = runner();
    let mut lease = lease();
    lease.items_end = 5;
    let params = &mut lease.workload.params;
    params.insert("rollouts_per_prompt".to_string(), 1.into());
    params.insert("max_tokens".to_string(), 8.into());
    let score = async |text: &str, tokens: &str, reason: &str| {
        let output = format!(
            "{{\"item\":4,\"rollout\":0,\"text\":\"{text}\",{tokens}\
             \"finish_reason\":\"{reason}\",\"passed\":false}}\n"
        );
        let found = runner
            .score(&all_of(&lease), output.as_bytes())
            .await
            .unwrap();
        found.scores[0]
    };
    let impossible = Score::from([1000.0, 0.0]);
    let usual = score("To find", "", "stop").await;
    assert_ne!(usual, impossible);
    // "To", " find"
    assert_eq!(
        score("To find", "\"tokens\":[1249,1477],", "stop").await,
        usual
    );
    // "T", "o", " find"
    let spelled = score("To find", "\"tokens\":[51,78,1477],", "stop").await;
    assert_ne!(spelled, impossible);
    assert!(spelled.temperature > usual.temperature + 1.0, "{spelled:?}");
    // The model has one more, but it shows no text, and the tokenizer does not know it.
    let padded = score("To find", "\"tokens\":[1249,1477,151900],", "stop").await;
    assert!(padded.temperature > usual.temperature + 1.0, "{padded:?}");

    for tokens in [
        "1249",             // Not the whole text.
        "1249,1477,1477",   // More than the text.
        "1249,1477,151644", // The start of a message, which no text would show.
        "1249,1477,151645", // The end of one.
        "1249,1477,4000000000",
        "",
    ] {
        let tokens = format!("\"tokens\":[{tokens}],");
        assert_eq!(
            score("To find", &tokens, "stop").await,
            impossible,
            "{tokens}"
        );
    }
    // A model that goes on after the end of its answer has not written it.
    let ended = "To<|im_end|> find";
    assert_eq!(score(ended, "", "stop").await, impossible);
    let tokens = "\"tokens\":[1249,151645,1477],";
    assert_eq!(score(ended, tokens, "stop").await, impossible);

    // The limit ends a text after eight tokens. It may cut a character in half.
    let eight = "\"tokens\":[1249,1477,700,1246,1753,432,7049,7049],";
    let text = "To find out how much it costs costs";
    assert_ne!(score(text, eight, "length").await, impossible);
    let short = eight.replace(",7049]", "]");
    let text = "To find out how much it costs";
    assert_eq!(score(text, &short, "length").await, impossible);
    assert_ne!(score(text, &short, "stop").await, impossible);
    // Nor could the model stop after them.
    let text = "To find out how much it costs costs";
    assert_eq!(score(text, eight, "stop").await, impossible);
    let half = eight.replace("7049]", "11162]");
    let text = "To find out how much it costs \u{fffd}";
    assert_ne!(score(text, &half, "length").await, impossible);
}

/// Whether one does must not depend on the hardware.
#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn a_text_may_outgrow_the_context_of_its_model() {
    let runner = runner();
    let mut lease = lease();
    let params = &mut lease.workload.params;
    params.insert("temperature".to_string(), 0.0.into());
    params.insert("rollouts_per_prompt".to_string(), 1.into());
    params.insert("max_tokens".to_string(), 200.into());
    let usual = runner.run(&lease).await.unwrap();
    alter_model(&mut lease, "short", "config.json", |config| {
        config["max_position_embeddings"] = 64.into();
    })
    .await;
    assert_eq!(runner.run(&lease).await.unwrap(), usual);
}

/// A text that nobody can score would pass as unaudited.
#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn a_model_that_cannot_stop_did_not() {
    let mut lease = lease();
    let params = &mut lease.workload.params;
    params.insert("rollouts_per_prompt".to_string(), 1.into());
    for (name, setting) in [
        ("config.json", "eos_token_id"),
        ("generation_config.json", "eos_token_id"),
        // Not removed, because the tokenizer of this model has a default.
        ("tokenizer_config.json", "eos_token"),
    ] {
        let copy = format!("without-{}", name.trim_end_matches(".json"));
        alter_model(&mut lease, &copy, name, |file| file[setting] = Value::Null).await;
    }
    let runner = runner();
    let found = runner.score(&all_of(&lease), FOREIGN_TEXT).await.unwrap();
    assert!(found.scores.contains(&Score::from([1000.0, 0.0])));
    assert!(!fits_model(&found.scores), "{:?}", found.scores);

    // It writes up to the limit, which is more than a runtime reads at once.
    let params = &mut lease.workload.params;
    params.insert("max_tokens".to_string(), 1_200.into());
    params.insert("temperature".to_string(), 0.8.into());
    let own = runner.run(&lease).await.unwrap();
    let ends = std::str::from_utf8(&own.bytes).unwrap();
    assert_eq!(ends.matches("\"finish_reason\":\"length\"").count(), 4);
    let found = runner.score(&all_of(&lease), &own.bytes).await.unwrap();
    assert!(fits_model(&found.scores), "{:?}", found.scores);
    lease.job_id = "another job".to_string();
    let copied = runner.score(&all_of(&lease), &own.bytes).await.unwrap();
    assert!(!fits_model(&copied.scores), "{:?}", copied.scores);
}

#[tokio::test]
#[ignore = "needs a GPU and an installed runtime"]
async fn unusable_shards_say_why() {
    let runner = runner();
    let mut unlike = lease();
    let params = &mut unlike.workload.params;
    params.insert("rollouts_per_prompt".to_string(), 1.into());
    alter_model(&mut unlike, "longrope", "config.json", |config| {
        config["rope_scaling"] = serde_json::json!({ "type": "longrope" });
    })
    .await;
    let err = runner
        .score(&all_of(&unlike), FOREIGN_TEXT)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("with longrope"), "{err}");

    let mut wrong_field = lease();
    let params = &mut wrong_field.workload.params;
    params.insert("prompt_field".to_string(), "question".into());
    let err = runner.run(&wrong_field).await.unwrap_err();
    assert!(err.to_string().contains("no text in 'question'"), "{err}");

    let mut unanswered = lease();
    let verifier = unanswered.workload.verifier.as_mut().unwrap();
    verifier.answer_field = "code".to_string();
    let err = runner.run(&unanswered).await.unwrap_err();
    assert!(err.to_string().contains("no readable answer"), "{err}");
}
