use clap::Subcommand;
use std::collections::BTreeSet;
use std::path::PathBuf;

use super::{Preview, Target, invoke, render, source};
use hearth_cli::setup::error::{Fault, Result};
use hearth_cli::setup::format::{self, Format};
use hearth_cli::setup::operation::{self, Operation};
use hearth_cli::setup::plan::Change;
use hearth_cli::setup::{roots, settings, store};
use serde_json::{Value, json};

#[derive(Debug, Subcommand)]
pub enum WriteConfig {
    #[command(
        about = "Preview one or more assignments. Use raw text for strings and JSON for other types. Never supply key bytes."
    )]
    Set {
        #[command(flatten)]
        preview: Preview,
        #[arg(required=true,num_args=1..,value_name="KEY=VALUE")]
        changes: Vec<String>,
    },
    #[command(
        about = "Preview removal of overrides. Recheck the resulting defaults before applying."
    )]
    Unset {
        #[command(flatten)]
        preview: Preview,
        #[arg(required=true,num_args=1..,value_name="KEY")]
        keys: Vec<String>,
    },
    #[command(
        about = "Preview a snapshot or legacy TOML import. Retain the original file and source-relative paths. Existing unrelated fields are preserved."
    )]
    Import {
        #[command(flatten)]
        preview: Preview,
        #[arg(
            long,
            value_name = "FILE",
            help = "Read a regular file or - for bounded stdin."
        )]
        input: PathBuf,
        #[arg(long, help = "Format of the source file.")]
        format: Format,
        #[arg(long, help = "Absolute directory for relative paths read from stdin.")]
        base_dir: Option<PathBuf>,
    },
    #[command(
        about = "Export a redacted snapshot. Full backups and daemon TOML require --local --out. No private key bytes."
    )]
    Export {
        #[command(flatten)]
        target: Target,
        #[arg(
            long,
            default_value = "json",
            help = "Legacy conversions reject unsupported restrictions or missing work types."
        )]
        format: Format,
        #[arg(
            long,
            requires = "out",
            help = "Include local references in a private file on this host."
        )]
        local: bool,
        #[arg(
            long,
            help = "Write a new private file. Never overwrite an existing file."
        )]
        out: Option<PathBuf>,
    },
    #[command(
        about = "Plan a new revision with previous settings. Excludes consent, grants and running services."
    )]
    Restore {
        #[command(flatten)]
        preview: Preview,
        #[arg(long,value_parser=clap::value_parser!(u32).range(1..),help="Retained profile revision.")]
        revision: u32,
    },
}

impl WriteConfig {
    pub fn run(self) -> std::process::ExitCode {
        match self {
            Self::Set { preview, changes } => preview.plan(|| {
                Ok(Change::Set {
                    settings: settings::assignments(&changes, &std::env::current_dir()?)?,
                })
            }),
            Self::Unset { preview, keys } => preview.plan(|| {
                let n = keys.len();
                let keys = keys.into_iter().collect::<BTreeSet<_>>();
                if keys.len() != n {
                    return Err(Fault::Input("duplicate_key"));
                }
                Ok(Change::Unset { keys })
            }),
            Self::Import {
                preview,
                input,
                format,
                base_dir,
            } => preview.plan(|| {
                Ok(Change::Import {
                    profile: source(&input, format, base_dir.as_deref())?,
                })
            }),
            Self::Export {
                target,
                format,
                local,
                out,
            } => render(export(&target, format, local, out), target.json),
            Self::Restore { preview, revision } => {
                preview.plan(|| Ok(Change::Restore { revision }))
            }
        }
    }
}

fn export(target: &Target, format: Format, local: bool, out: Option<PathBuf>) -> Result<Value> {
    if target.via.is_some() {
        return Err(Fault::Unavailable);
    }
    let content = if matches!(format, Format::Json) {
        let data = invoke(target, Operation::Export { local })?;
        if out.is_none() && !local {
            return Ok(data);
        }
        store::encode(&data)?
    } else {
        if !local {
            return Err(Fault::Input("local"));
        }
        let store = store::Store::open(&store::home()?, false)?;
        let (_, p) = operation::current(&store, &target.profile)?;
        let resolved = p.resolved(&roots::base(&store.root, &target.profile))?;
        format::toml_text(&resolved, format)?
    };
    let out = out.ok_or(Fault::Input("out"))?;
    if out == std::path::Path::new("-") {
        return Err(Fault::Input("out"));
    }
    crate::draft::exclusive(&out, content.as_bytes())?;
    Ok(json!({"exported":true,"local":local,"bytes":content.len()}))
}
