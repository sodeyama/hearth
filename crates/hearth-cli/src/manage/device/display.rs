use super::{ExitCode, Fault, Local, Path, PathBuf, Result, Value, render, transport};
use clap::Subcommand;
use hearth_cli::setup::{display, input, store};
use hearth_client::display::{Action, Fields, Proof};
use hearth_core::names::is_lower_hex;
use serde_json::json;

#[derive(Debug, Subcommand)]
pub enum Screen {
    #[command(
        about = "Create a temporary public request on a dedicated console without a member identity or inbox."
    )]
    Request {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "The member who submitted the experiment.")]
        owner: String,
        #[arg(
            long,
            help = "New public request file. Verify its fingerprint separately."
        )]
        out: PathBuf,
    },
    #[command(
        about = "Approve exactly one display, job, alias, field set and lifetime. Member console only."
    )]
    Grant {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Public request file, or - for stdin.")]
        request: PathBuf,
        #[arg(long, help = "Full SHA-256 fingerprint verified separately.")]
        fingerprint: String,
        #[arg(long, help = "One job ID owned by this member.")]
        job: String,
        #[arg(
            long,
            help = "Neutral public label, 1 to 24 ASCII letters, digits, dashes or underscores."
        )]
        alias: String,
        #[arg(long,value_parser=["phase","counts","both"],help="Which observations to share.")]
        fields: String,
        #[arg(long,value_parser=clap::value_parser!(u32).range(1..=3600),help="Lifetime from approval. Up to one hour.")]
        ttl_secs: u32,
    },
    #[command(about = "List live display permissions for this member.")]
    List(Local),
    #[command(about = "Revoke a display permanently. Member console only.")]
    Revoke {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Display ID returned by display list.")]
        id: String,
    },
    #[command(about = "Read the authorized projection once, using only this display's key.")]
    Read {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Local display ID returned by display request.")]
        id: String,
    },
}

fn manage(local: &Local, action: Action) -> Result<Value> {
    let (owner, client) = local.console(None)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let grants = runtime
        .block_on(client.displays(action))
        .map_err(transport)?;
    Ok(json!({"owner":owner,"grants":grants}))
}

impl Screen {
    pub fn run(self) -> ExitCode {
        match self {
            Self::Request { local, owner, out } => {
                let result = (|| {
                    if out == Path::new("-") || out.try_exists()? {
                        return Err(Fault::Input("out"));
                    }
                    let proof =
                        display::prepare(&local.profile, &owner, chrono::Utc::now().timestamp())?;
                    crate::draft::exclusive(&out, store::encode(&proof)?.as_bytes())?;
                    Ok(
                        json!({"id":proof.id,"fingerprint":proof.fingerprint(),"owner":owner,"expires":proof.expires,"scope":"one-job"}),
                    )
                })();
                render(result, local.json)
            }
            Self::Grant {
                local,
                request,
                fingerprint,
                job,
                alias,
                fields,
                ttl_secs,
            } => {
                let result = (|| {
                    let proof: Proof = serde_json::from_str(&input::read(&request)?)
                        .map_err(|_| Fault::Input("request"))?;
                    if !proof.authentic() || proof.fingerprint() != fingerprint {
                        return Err(Fault::Input("fingerprint"));
                    }
                    if !is_lower_hex(&job, 32) || !hearth_client::display::alias_ok(&alias) {
                        return Err(Fault::Input("scope"));
                    }
                    let fields = match fields.as_str() {
                        "phase" => Fields::Phase,
                        "counts" => Fields::Counts,
                        "both" => Fields::Both,
                        _ => return Err(Fault::Input("fields")),
                    };
                    manage(
                        &local,
                        Action::Grant {
                            proof: Box::new(proof),
                            job,
                            alias,
                            fields,
                            ttl_secs,
                        },
                    )
                })();
                render(result, local.json)
            }
            Self::Revoke { local, id } => {
                let result = if is_lower_hex(&id, 32) {
                    manage(&local, Action::Revoke { id })
                } else {
                    Err(Fault::Input("id"))
                };
                render(result, local.json)
            }
            Self::List(local) => render(manage(&local, Action::List), local.json),
            Self::Read { local, id } => {
                let result = (|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    let view = runtime.block_on(display::read(&local.profile, &id))?;
                    Ok(json!(view))
                })();
                render(result, local.json)
            }
        }
    }
}
