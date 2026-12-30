use crate::{
    draft,
    machine::{self, Failure},
};
use clap::Args;
use hearth_client::auth::sha256_hex;
use hearth_core::{JobManifest, manifest::APPROVED_OPEN_LICENSES, parse_manifest_toml};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    process::ExitCode,
};

mod compose;

const MAX_INPUT: u64 = 8192;
const DATASET: &str = "gsm-hard";
const MODELS: [(&str, &str); 2] = [
    (
        "qwen-0.5b",
        include_str!("../../../examples/gsm-hard-small.hearth.toml"),
    ),
    (
        "qwen-7b",
        include_str!("../../../examples/gsm-hard-rlvr.hearth.toml"),
    ),
];

#[derive(Debug, Args)]
pub struct Options {
    #[arg(long, conflicts_with_all = ["input", "out"], required_unless_present = "input",
        help = "List fixed model and dataset versions, licenses and field names.")]
    catalog: bool,
    #[arg(
        long,
        value_name = "FILE",
        help = "Read JSON from a regular file or - for stdin (8 KiB). Fields: model, dataset, name, author, guild, license, publish_target, rollouts_per_prompt (1-256), max_tokens (1-32768), shard_size (positive), mode (guild, named or automatic)."
    )]
    input: Option<PathBuf>,
    #[arg(
        long,
        value_name = "NEW_FILE",
        requires = "input",
        help = "Write a new local TOML file. Named and automatic only produce templates for hearth network draft. Omit to estimate only."
    )]
    out: Option<PathBuf>,
    #[arg(
        long,
        help = "Write one versioned JSON response without paths or member identity."
    )]
    json: bool,
}

#[derive(Deserialize, Serialize, Copy, Clone, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Guild,
    Named,
    Automatic,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    model: String,
    dataset: String,
    name: String,
    author: String,
    guild: String,
    license: String,
    publish_target: String,
    rollouts_per_prompt: u32,
    max_tokens: u32,
    shard_size: u32,
    mode: Mode,
}

fn manifest(id: &str) -> Result<JobManifest, Failure> {
    let (_, source) = MODELS
        .iter()
        .find(|(key, _)| *key == id)
        .ok_or(Failure::Input)?;
    parse_manifest_toml(source).map_err(|_| Failure::InvalidResponse)
}

fn catalog() -> Result<Value, Failure> {
    let mut models = vec![];
    for (id, _) in MODELS {
        let m = manifest(id)?;
        let w = m.workload;
        models.push(json!({
            "model":id, "model_uri":w.model_uri, "model_revision":w.model_revision,
            "dataset":DATASET, "dataset_uri":w.dataset_uri, "dataset_sha256":w.dataset_sha256,
            "dataset_items":w.dataset_items, "min_vram_gb":m.scheduling.min_vram_gb,
            "ncu_per_shard":m.scheduling.ncu_per_shard, "runtimes":w.runtimes,
            "rollouts_per_prompt":w.params["rollouts_per_prompt"], "max_tokens":w.params["max_tokens"],
            "shard_size":m.scheduling.shard_size, "publication_deadline_hours":m.artifact.publication_deadline_hours,
            "guild_spot_check_rate":m.scheduling.spot_check_rate
        }));
    }
    Ok(
        json!({"ok":true,"models":models,"licenses":APPROVED_OPEN_LICENSES,
        "modes":["guild","named","automatic"], "max_input_bytes": MAX_INPUT,
        "fields":["model","dataset","name","author","guild","license","publish_target",
            "rollouts_per_prompt","max_tokens","shard_size","mode"]}),
    )
}

fn read(path: &Path) -> Result<Request, Failure> {
    let text = if path == Path::new("-") {
        let mut text = String::new();
        io::stdin()
            .take(MAX_INPUT + 1)
            .read_to_string(&mut text)
            .map_err(|_| Failure::Input)?;
        if text.len() as u64 > MAX_INPUT {
            return Err(Failure::Input);
        }
        text
    } else {
        draft::limited(path, MAX_INPUT)?
    };
    serde_json::from_str(&text).map_err(|_| Failure::Input)
}

fn prepare(options: &Options) -> Result<Value, Failure> {
    if options.catalog {
        return catalog();
    }
    let input = read(options.input.as_deref().ok_or(Failure::Input)?)?;
    let (bytes, quote) = compose::build(&input)?;
    if let Some(path) = &options.out {
        draft::exclusive(path, bytes.as_bytes()).map_err(|_| Failure::Unavailable)?;
    }
    Ok(
        json!({"ok":true,"mode":input.mode, "manifest_sha256":sha256_hex(bytes.as_bytes()),
        "state":if input.mode==Mode::Guild {"manifest"} else {"template"},
        "stored":options.out.is_some(), "submitted":false, "reserved":false, "quote":quote}),
    )
}

pub fn run(options: Options) -> ExitCode {
    let data = match prepare(&options) {
        Ok(data) => data,
        Err(error) if options.json => return error.exit(),
        Err(error) => {
            eprintln!(
                "hearth rollout: {}. Check the catalog, input fields and output path.",
                error.code()
            );
            return ExitCode::FAILURE;
        }
    };
    if options.json {
        return machine::result(data);
    }
    if options.catalog {
        println!("{}", serde_json::to_string_pretty(&data).unwrap());
    } else {
        let q = &data["quote"];
        println!(
            "{} shards   {} answers   {:.4} NCU (writing {:.4}, audit {:.4})",
            q["shards"],
            q["answers"],
            q["estimated_ncu"].as_f64().unwrap(),
            q["writing_ncu"].as_f64().unwrap(),
            q["audit_ncu"].as_f64().unwrap()
        );
        if data["state"] == "template" {
            println!("Incomplete member template. Choose writers with hearth network draft.");
        } else {
            println!("Local Guild only. Any eligible member may write.")
        }
        if options.out.is_some() {
            println!(
                "Saved unsigned TOML. SHA-256 {}",
                data["manifest_sha256"].as_str().unwrap()
            );
        }
        println!(
            "Estimate only. Extra scoring and escrow may apply. No budget, reservation or submission."
        );
    }
    ExitCode::SUCCESS
}
