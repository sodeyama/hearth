use crate::{
    draft,
    machine::{self, Failure},
};
use clap::{Args, Subcommand};
use hearth_client::managed::{Inventory, Preview};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

mod binding;
mod host;
pub(crate) mod proposal;
pub(crate) mod read;
pub(crate) mod stop;

#[derive(Debug, Args)]
pub struct Options {
    #[command(subcommand)]
    action: Action,
    #[arg(
        long,
        global = true,
        help = "Print one versioned owner-only JSON object. Never give private output to a tool."
    )]
    json: bool,
}

#[derive(Debug, Subcommand)]
enum Action {
    #[command(
        about = "Controller operator only. Register a separately reviewed execution binding in the existing private controller database. No service start or offer."
    )]
    RegisterBinding {
        #[arg(
            long,
            help = "Local controller profile with private device control enabled."
        )]
        profile: String,
        #[arg(long,value_parser=clap::value_parser!(u32).range(1..),help="Exact reviewed controller profile revision.")]
        revision: u32,
        #[arg(
            long,
            value_name = "FILE",
            help = "Independent local pin, including physical pool and host public key."
        )]
        pin: PathBuf,
        #[arg(
            long,
            value_name = "FILE",
            help = "Signed registration from the private owner console."
        )]
        registration: PathBuf,
        #[arg(
            long,
            value_name = "REFERENCE",
            help = "Verify the exact binding reference with the owner and worker."
        )]
        confirm: String,
    },
    #[command(
        about = "Review a pending execution binding against an independently pinned host and the owner's controller. No consent to sharing."
    )]
    ReviewBinding {
        #[arg(long, help = "Owner console profile bound to the home controller.")]
        profile: String,
        #[arg(
            long,
            value_name = "FILE",
            help = "Independently verified private host pin."
        )]
        pin: PathBuf,
        #[arg(
            long,
            value_name = "FILE",
            help = "Private binding request from the worker."
        )]
        request: PathBuf,
        #[arg(
            long,
            requires = "out",
            value_name = "REFERENCE",
            help = "Owner only. Sign enrollment for this exact reviewed binding reference."
        )]
        confirm: Option<String>,
        #[arg(
            long,
            requires = "confirm",
            value_name = "FILE",
            help = "New private file for the controller operator."
        )]
        out: Option<PathBuf>,
    },
    #[command(
        about = "Print the public execution key for a separately provisioned private 32-byte hex seed on stdin. No registration."
    )]
    ExecutionPublic,
    #[command(
        about = "Prove an execution key on a freshly paired worker. Read the separate private hex seed from stdin. Intake stays off."
    )]
    BindWorker {
        #[arg(
            long,
            help = "Control-only worker profile with a current authenticated report."
        )]
        profile: String,
        #[arg(long,value_parser=clap::value_parser!(u32).range(1..),help="Exact worker profile revision reviewed locally.")]
        revision: u32,
        #[arg(
            long,
            value_name = "FILE",
            help = "Independent private host pin. Verify its pool, keys and generation locally."
        )]
        pin: PathBuf,
        #[arg(
            long,
            value_name = "FILE",
            help = "New private binding file for the owner's separate review."
        )]
        out: PathBuf,
    },
    #[command(
        about = "Seal one private proposal offline for an agent. No job or order signature, submission, reservation or charge."
    )]
    HandoffDraft {
        #[arg(help = "Fixed private owner template with the device scope placeholder.")]
        template: PathBuf,
        #[arg(
            long,
            value_name = "FILE",
            help = "Original private inventory for this proposal."
        )]
        inventory: PathBuf,
        #[arg(
            long,
            required = true,
            value_name = "ID",
            help = "Select one execution device. Repeat for an explicit set of up to 32."
        )]
        device: Vec<String>,
        #[arg(long, help = "Profile of the owner with the exact controller pin.")]
        profile: String,
        #[arg(
            long,
            help = "Private inbox for the owner. Keep its contents away from readers."
        )]
        inbox: PathBuf,
        #[arg(
            long,
            value_name = "FILE",
            help = "New 15-minute summary for a single reader. Existing copies cannot be recalled."
        )]
        out: PathBuf,
    },
    #[command(
        about = "Check a fixed selection with the pinned controller and export 45-second counts for one reader. No reservation."
    )]
    HandoffCapacity {
        #[arg(help = "Private owner template with the device scope placeholder.")]
        template: PathBuf,
        #[arg(long, value_name = "FILE", help = "Original private owner inventory.")]
        inventory: PathBuf,
        #[arg(
            long,
            required_unless_present = "empty",
            conflicts_with = "empty",
            value_name = "ID",
            help = "Select an enrolled execution device. Repeat for up to 32 devices."
        )]
        device: Vec<String>,
        #[arg(
            long,
            help = "Check an explicitly empty selection. Never selects all devices."
        )]
        empty: bool,
        #[arg(long, help = "Owner profile bound to this inventory and controller.")]
        profile: String,
        #[arg(
            long,
            value_name = "FILE",
            help = "Create a new counts-only summary for one reader."
        )]
        out: PathBuf,
    },
    #[command(about = "Export setup guidance for one reader. No credentials, changes or network.")]
    HandoffSetup {
        #[arg(
            long,
            required_unless_present = "catalog",
            conflicts_with = "catalog",
            help = "Inspect one local profile, including an unconfigured profile."
        )]
        profile: Option<String>,
        #[arg(
            long,
            value_name = "FILE",
            help = "Inspect saved hearth -h --json output, including the v0.1.0 text help."
        )]
        catalog: Option<PathBuf>,
        #[arg(
            long,
            value_name = "FILE",
            help = "New 15-minute summary for one reader."
        )]
        out: PathBuf,
    },
    #[command(
        about = "Derive one private NVIDIA pool ID offline. Pipe the single UUID from nvidia-smi --query-gpu=uuid --format=csv,noheader into stdin. No reservation or intake."
    )]
    NvidiaPool,
    #[command(
        about = "Observe local Linux sleep and clock evidence. Never permits intake, contacts a scheduler or reserves a device."
    )]
    HostCheck {
        #[arg(long,default_value_t=2,value_parser=clap::value_parser!(u16).range(2..=600),help="Take 2 to 600 samples at 100 ms intervals. Stop on the first gap or inconsistent reading.")]
        samples: u16,
    },
    #[command(
        about = "Give one reader the counts for one stop, valid for 60 seconds. Never sends a stop."
    )]
    HandoffStop {
        #[arg(
            value_name = "REQUEST",
            help = "Exact private stop request ID from the owner history."
        )]
        request_id: String,
        #[arg(long, help = "Owner console profile. Keep its credentials private.")]
        profile: String,
        #[arg(
            long,
            value_name = "FILE",
            help = "New file for one intended reader. A copy cannot be recalled."
        )]
        out: PathBuf,
    },
    #[command(
        about = "Read intake, execution, idle and return counts for an existing private stop. Never sends a stop."
    )]
    StopStatus {
        #[arg(
            value_name = "REQUEST",
            help = "Full 32-character request ID from hearth device history."
        )]
        request_id: String,
        #[arg(
            long,
            help = "Owner console profile with the exact controller and member."
        )]
        profile: String,
    },
    #[command(
        about = "Give one agent a new 15-minute counts-only file for the existing agent and MCP tools."
    )]
    Handoff {
        #[arg(help = "Full private job ID. The exported reference will be different.")]
        job: String,
        #[arg(
            long,
            help = "Include queued, held, unverified and exhausted counts. Requires a reader with managed progress support."
        )]
        detail: bool,
        #[arg(long, help = "Owner console profile. Do not share its credentials.")]
        profile: String,
        #[arg(
            long,
            value_name = "FILE",
            help = "New summary for one intended reader. A copy cannot be recalled."
        )]
        out: PathBuf,
    },
    #[command(about = "Read this member's enrolled execution devices from the pinned controller.")]
    Inventory {
        #[arg(
            long,
            help = "Existing owner console profile. Uses the exact configured identity, URL and pin."
        )]
        profile: String,
        #[arg(
            long,
            value_name = "FILE",
            help = "Create a new private inventory with a fresh salt for one draft. Never overwrite."
        )]
        out: Option<PathBuf>,
    },
    #[command(
        about = "Read one page of observed attempts for an exact private job. A start report is historical."
    )]
    Status {
        #[arg(help = "Full managed job ID.")]
        job: String,
        #[arg(
            long,
            help = "Existing owner console profile. Uses the exact configured identity, URL and pin."
        )]
        profile: String,
        #[arg(
            long,
            default_value_t = 0,
            help = "First zero-based shard index. At most 64 rows per page."
        )]
        from: u32,
    },
    #[command(
        about = "Estimate an unsigned local template. No connection, signing, submission or change of consent."
    )]
    Preview {
        #[arg(
            help = "Local hearth/v1alpha2 template with device_scope set to \"@owner_devices@\"."
        )]
        template: PathBuf,
        #[arg(
            long,
            value_name = "FILE",
            help = "Private owner inventory and salt for this draft."
        )]
        inventory: PathBuf,
        #[arg(
            long,
            required = true,
            value_name = "ID",
            help = "Full device ID from this inventory. Repeat for an explicit set of up to 32."
        )]
        device: Vec<String>,
    },
}

pub(crate) struct Draft {
    pub inventory: Inventory,
    template: String,
}

impl Draft {
    pub fn read(template: &Path, file: &Path) -> Result<Self, Failure> {
        let template = draft::limited(template, 64 * 1024)?;
        let bytes = draft::limited(file, 64 * 1024)?;
        let inventory: Inventory = serde_json::from_str(&bytes).map_err(|_| Failure::Input)?;
        if !inventory.valid() {
            return Err(Failure::Input);
        }
        Ok(Self {
            inventory,
            template,
        })
    }

    pub fn review(&self, ids: &[String]) -> Result<Preview, Failure> {
        self.inventory
            .preview(&self.template, ids)
            .ok_or(Failure::Input)
    }
}

pub(crate) fn target_mode(count: usize) -> &'static str {
    match count {
        0 => "none",
        1 => "one device",
        _ => "allowed set",
    }
}

pub(crate) fn review(p: &Preview) -> Vec<String> {
    let q = &p.quote;
    let w = &p.workload;
    let mut lines = vec![
        "hearth   /   My experiments   /   Unsigned preview".into(),
        "OFFLINE   No approval, submission, confirmed availability or charge".into(),
        format!(
            "{}   {} selected   {} shards   {} NCU estimated",
            target_mode(p.selected.len()),
            p.selected.len(),
            q.shards,
            q.estimated_ncu
        ),
        format!(
            "Generation {} NCU   Audits {} NCU   Posted 0 NCU",
            q.writing_ncu, q.audit_ncu
        ),
        "Two likelihood scores on every shard. Extra scores may cost more.".into(),
        "Bond and spending limits unknown. Estimate only. No external scoring.".into(),
        format!("Home member and sole writer    {}", p.owner.member),
        format!("Home controller               {}", p.owner.guild.domain),
        "Audience   Owner, selected workers, home operator and eligible independent home auditors"
            .into(),
        "Extra devices do not count as independent auditors.".into(),
    ];
    for d in &p.selected {
        lines.push(format!(
            "  {}   generation {}",
            d.target.id, d.target.generation
        ));
    }
    lines.extend([
        format!(
            "Inputs     {} items   {} per shard   {} rollouts per item",
            w.dataset_items, p.shard_size, p.rollouts_per_prompt
        ),
        format!("Model      {} @ {}", w.model_uri, w.model_revision),
        format!("Dataset    {}", w.dataset_uri),
        format!("SHA-256    {}", w.dataset_sha256),
        format!("Workload   {}   minimum {} GiB", w.primitive, p.min_vram_gb),
        format!("Runtimes   {}", w.runtimes.join(", ")),
        format!(
            "Publish    {}   {}   within {} h",
            p.artifact.publish_target, p.license, p.artifact.publication_deadline_hours
        ),
        format!("Controller key   {}", p.owner.guild.key),
        format!("Member key       {}", p.owner.key),
        format!("Scope            {}", p.device_scope),
        format!("Candidate job    {}", p.job),
        format!("Manifest SHA-256 {}", p.manifest_sha256),
    ]);
    lines
        .into_iter()
        .map(|s| s.escape_default().to_string())
        .collect()
}

type Output = Result<(Value, Vec<String>), Failure>;

fn nvidia_pool() -> Output {
    use hearth_daemon::custody::NvidiaGpu;
    use std::io::{IsTerminal, Read};

    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(Failure::Input);
    }
    let mut bytes = Vec::new();
    stdin
        .lock()
        .take(42)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Input)?;
    let gpu = NvidiaGpu::from_inventory(&bytes).ok_or(Failure::Input)?;
    let pool = hex::encode(gpu.pool());
    Ok((
        json!({"ok":true,"pool":pool,"reserved":false,"managed_intake":false}),
        vec![pool],
    ))
}

impl Action {
    fn execute(self) -> Output {
        match self {
            Action::RegisterBinding {
                profile,
                revision,
                pin,
                registration,
                confirm,
            } => binding::register(&profile, revision, &pin, &registration, &confirm),
            Action::ReviewBinding {
                profile,
                pin,
                request,
                confirm,
                out,
            } => binding::review(
                &profile,
                &pin,
                &request,
                confirm.as_deref().zip(out.as_deref()),
            ),
            Action::ExecutionPublic => binding::public(),
            Action::BindWorker {
                profile,
                revision,
                pin,
                out,
            } => binding::prove(&profile, revision, &pin, &out),
            Action::NvidiaPool => nvidia_pool(),
            Action::HandoffDraft {
                template,
                inventory,
                device,
                profile,
                inbox,
                out,
            } => proposal::export(&template, &inventory, device, &profile, &inbox, &out),
            Action::HandoffCapacity {
                template,
                inventory,
                device,
                empty,
                profile,
                out,
            } => {
                if empty != device.is_empty() {
                    return Err(Failure::Input);
                }
                let d = Draft::read(&template, &inventory)?;
                let query = d
                    .inventory
                    .capacity(&d.template, &device)
                    .ok_or(Failure::Input)?;
                crate::agent::planning::handoff_capacity(query, &profile, &out)
            }
            Action::HandoffSetup {
                profile,
                catalog,
                out,
            } => {
                let expires =
                    crate::agent::planning::handoff(profile.as_deref(), catalog.as_deref(), &out)?;
                Ok((
                    json!({"ok":true,"scope":"setup","read_only":true,"expires_at":expires}),
                    vec![format!(
                        "Exported setup guidance for one reader. Expires {}",
                        read::timestamp(expires * 1000)
                    )],
                ))
            }
            Action::HostCheck { samples } => Ok(host::observe(samples)),
            Action::StopStatus {
                request_id,
                profile,
            } => stop::status(&profile, &request_id),
            Action::HandoffStop {
                request_id,
                profile,
                out,
            } => {
                if !hearth_core::names::is_lower_hex(&request_id, 32) {
                    return Err(Failure::Input);
                }
                let observed = stop::current(&read::route(&profile)?, &request_id)?;
                let expires = crate::agent::stop_handoff(observed.counts, observed.at, &out)?;
                Ok((
                    json!({"ok":true,"expires_at":expires,"scope":"stop_counts","read_only":true}),
                    vec![format!(
                        "One historical stop observation. Expires {}",
                        read::timestamp(expires * 1000)
                    )],
                ))
            }
            Action::Handoff {
                job,
                detail,
                profile,
                out,
            } => {
                use hearth_client::managed::view::{Inspect, Readout};
                let report =
                    read::current(&read::route(&profile)?, Inspect::Status { job, from: 0 })?;
                let Readout::Status { page } = report.data else {
                    return Err(Failure::InvalidResponse);
                };
                let expires = if detail {
                    crate::agent::planning::handoff_progress(&page, report.observed_at_ms, &out)?
                } else {
                    crate::agent::managed_handoff(&page, report.observed_at_ms, &out)?
                };
                Ok((
                    json!({"ok":true,"expires_at":expires,"scope":"counts","read_only":true}),
                    vec![format!(
                        "Read-only counts for one reader. Expires {}",
                        read::timestamp(expires * 1000)
                    )],
                ))
            }
            Action::Inventory { profile, out } => read::inventory(&profile, out.as_deref()),
            Action::Status { profile, job, from } => read::status(&profile, job, from),
            Action::Preview {
                template,
                inventory,
                device,
            } => {
                let d = Draft::read(&template, &inventory)?;
                let p = d.review(&device)?;
                Ok((
                    json!({"ok":true,"preview":p,"mode":target_mode(p.selected.len()),
                    "inventory_observed_ms":d.inventory.observed_at_ms,
                    "audit":{"method":"likelihood","all_shards":true,"scores_quoted":2,"external":false},
                    "estimate_only":true,"bond_ncu":null,"posted_ncu":0,"signed":false,"submitted":false,"managed_intake":false}),
                    review(&p),
                ))
            }
        }
    }
}

pub fn run(opts: Options) -> ExitCode {
    match opts.action.execute() {
        Ok((data, _)) if opts.json => machine::result(data),
        Ok((_, lines)) => match crate::remote::print(&(lines.join("\n") + "\n")) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
        Err(e) if opts.json => e.exit(),
        Err(e) => {
            eprintln!(
                "hearth managed: {}. Check the selected files, identity and exact request, device or job ID.",
                e.code()
            );
            ExitCode::from(match e {
                Failure::Input => 2,
                Failure::Unavailable => 3,
                Failure::Offline => 4,
                Failure::InvalidResponse => 5,
            })
        }
    }
}
