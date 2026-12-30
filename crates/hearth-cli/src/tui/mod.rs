mod action;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod channel;
mod confirmation;
mod dashboard;
mod demo;
mod device_stop;
mod display;
mod interactive;
mod inventory;
mod invitation;
mod local;
mod managed;
mod network;
mod picker;
mod practice;
mod proposal;
mod readers;
mod review;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod sharing;
mod state;
mod terminal;
mod view;

use chrono::Utc;
use clap::Args;
use hearth_client::Client;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::machine::{Failure, bounded};
use crate::remote::Connection;
use demo::Scene;
use state::{Data, Link, Page};

#[derive(Debug, Args)]
pub struct Options {
    #[command(flatten)]
    pub(crate) connection: Connection,
    #[arg(long,requires="profile",conflicts_with_all=["demo","job","review"],help="Open only local controller and worker status for this profile. No member credential or network required.")]
    pub(crate) services: bool,
    #[arg(long,requires="profile",conflicts_with_all=["demo","job","review","services"],help="Open tab 4 for private devices. Requires the profile's exact identity, URL and broker key.")]
    pub(crate) devices: bool,
    #[arg(long,requires="profile",conflicts_with_all=["demo","services","devices","job","review","display"],value_name="ID",help="Select one owned device by its full ID on tab 4. With --once show that device only.")]
    pub(crate) device: Option<String>,
    #[arg(long,requires="device",value_parser=clap::value_parser!(u32).range(1..),help="Open only this generation of the selected device.")]
    generation: Option<u32>,
    #[arg(long,requires="profile",conflicts_with_all=["services","devices","job","review","demo"],value_name="ID",help="Read one display grant. Ignores ambient member and broker settings. No interactive actions except quitting.")]
    pub(crate) display: Option<String>,
    #[arg(long,requires_all=["guild","invitation_keys"],conflicts_with_all=["profile","services","devices","device","job","review","demo","display"],value_name="FILE",help="Inspect signed evidence offline. No broker access, approval or enrollment.")]
    pub(crate) invitation: Option<PathBuf>,
    #[arg(long,requires="profile",conflicts_with_all=["services","devices","device","job","review","demo","display","invitation","managed_draft","managed"],help="Browse only current signed slot advertisements addressed to this member. Enter rechecks one slot. No broker changes.")]
    pub(crate) network: bool,
    #[arg(long,requires_all=["network","draft_out"],conflicts_with="once",value_name="FILE",help="Local unsigned template with explicit member mode. Space selects members on one page. W rechecks and saves without signing.")]
    draft_template: Option<PathBuf>,
    #[arg(long,requires_all=["network","draft_template"],conflicts_with="once",value_name="NEW_FILE",help="Write only an unsigned member draft to this new private path after W.")]
    draft_out: Option<PathBuf>,
    #[arg(long,requires="profile",conflicts_with_all=["services","devices","device","job","review","demo","display","invitation","managed_draft"],value_name="JOB",help="Follow private attempts read-only using the selected profile's pinned controller. Ignores ambient identity and broker variables.")]
    pub(crate) managed: Option<String>,
    #[arg(
        long,
        requires = "managed",
        help = "Group the last attempt per shard by device on the same page. Press d to switch views."
    )]
    by_device: bool,
    #[arg(long,requires="profile",conflicts_with_all=["services","devices","device","job","review","demo","display","invitation","managed_draft","managed","network"],value_name="REQUEST",help="Watch one existing owner stop and its execution confirmations. Read only. Never sends or repeats a stop.")]
    pub(crate) managed_stop: Option<String>,
    #[arg(long,requires_all=["profile","inbox"],conflicts_with_all=["services","devices","device","job","review","demo","display","invitation","managed_draft","managed","managed_stop","network"],value_name="ID",help="Review the original managed proposal. R then Y rejects it locally. No job submission.")]
    #[cfg_attr(
        any(target_os = "macos", target_os = "linux"),
        arg(conflicts_with = "agent_socket")
    )]
    managed_review: Option<String>,
    #[arg(
        long,
        requires = "managed",
        value_name = "SHARD",
        help = "First zero-based shard on the initial private page. Defaults to zero."
    )]
    from: Option<u32>,
    #[arg(long,requires="inventory",conflicts_with_all=["profile","services","devices","device","job","review","demo","display","invitation"],value_name="TEMPLATE",help="Choose this owner's exact device set offline. Space toggles, 1 selects only one, Enter reviews without signing.")]
    pub(crate) managed_draft: Option<PathBuf>,
    #[arg(
        long,
        requires = "managed_draft",
        value_name = "FILE",
        help = "Private inventory for the unsigned draft. Never treated as current capacity."
    )]
    inventory: Option<PathBuf>,
    #[arg(
        long,
        requires = "managed_draft",
        value_name = "ID",
        help = "Preselect one full device ID for review. Repeat to choose a set. No default selection."
    )]
    select: Vec<String>,
    #[arg(
        long,
        requires = "invitation",
        help = "Your local Guild domain for this invitation."
    )]
    guild: Option<String>,
    #[arg(
        long,
        requires_all = ["invitation", "peer_key"],
        group = "invitation_keys",
        help = "Independently verified public key of your Guild."
    )]
    broker_key: Option<String>,
    #[arg(
        long,
        requires_all = ["invitation", "broker_key"],
        help = "Independently verified public key of the other Guild."
    )]
    peer_key: Option<String>,
    #[arg(long, group = "invitation_keys", requires_all = ["invitation", "json"],
        conflicts_with_all = ["broker_key", "peer_key"],
        help = "Read a JSON object with broker_key and peer_key from a pipe or redirected file. No terminal prompt.")]
    pins_stdin: bool,
    #[arg(skip = 3_u64)]
    pub(crate) refresh: u64,
    #[arg(skip)]
    pub(crate) start: String,
    #[arg(
        long,
        conflicts_with = "review",
        help = "Open one of your own jobs directly."
    )]
    job: Option<String>,
    #[arg(long, help = "Open a draft without approving it.")]
    review: Option<String>,
    #[arg(
        long,
        env = "HEARTH_INBOX",
        hide_env_values = true,
        help = "Private owner directory containing locally sealed proposals."
    )]
    pub(crate) inbox: Option<PathBuf>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[arg(long,requires="reader_uid",conflicts_with_all=["demo","once","services","display","invitation","managed_draft","managed","managed_stop","network"],help="Absolute path for a local socket. Enable with V on a job.")]
    agent_socket: Option<PathBuf>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[arg(
        long,
        requires = "agent_socket",
        value_name = "UID[=LABEL]",
        help = "Local reader candidate. Repeat to choose one account in the terminal."
    )]
    reader_uid: Vec<sharing::Reader>,
    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "active",
        conflicts_with="profile",
        value_enum,
        help = "Use isolated examples. Never reads an identity or contacts a broker."
    )]
    demo: Option<Scene>,
    #[arg(long, help = "Print a single view and exit. Defaults to plain text.")]
    once: bool,
    #[arg(long, requires_all = ["invitation", "once"], help = "Emit the verified offline invitation summary without keys or signatures.")]
    json: bool,
}

async fn snapshot(client: &Client) -> Result<Data, Failure> {
    let member = bounded(client.own_balance()).await?;
    let jobs = bounded(client.own_jobs()).await?;
    let mut state = Data::empty(Link::Online);
    state.member = Some(member);
    state.jobs = jobs;
    state.observed = Some(Utc::now());
    Ok(state)
}

fn load(
    connection: &Connection,
    inbox: Option<&Path>,
    requested: Option<&str>,
    only: bool,
) -> Data {
    let mut data = if only {
        Data::empty(Link::Setup)
    } else {
        member(connection, inbox, requested)
    };
    data.local = connection
        .profile
        .as_deref()
        .and_then(|name| local::Local::read(name, only).ok());
    data
}

fn member(connection: &Connection, inbox: Option<&Path>, requested: Option<&str>) -> Data {
    match connection.identity.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Data::empty(Link::Setup),
        Ok(meta) if meta.is_file() => {}
        Ok(meta) if meta.is_symlink() && connection.identity.is_file() => {}
        _ => return Data::empty(Link::Denied),
    }
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Data::empty(Link::Offline);
    };
    runtime.block_on(async {
        let Ok(client) = connection.open() else {
            return Data::empty(Link::Denied);
        };
        let mut data = snapshot(&client).await.unwrap_or_else(|e| {
            Data::empty(match e {
                Failure::Unavailable => Link::Denied,
                Failure::Offline => Link::Offline,
                _ => Link::Invalid,
            })
        });
        if data.link == Link::Online
            && let Some(dir) = inbox
        {
            review::scan(
                &mut data,
                dir,
                connection,
                &client.credentials().identity,
                requested,
            );
        }
        if matches!(data.link, Link::Online | Link::Offline) {
            data.inventory = inventory::Inventory::read(
                connection,
                &client.credentials().identity,
                data.link == Link::Online,
            )
            .await;
        }
        if !connection.still_current(&client) {
            return Data::empty(Link::Denied);
        }
        data.scope = Some(client.credentials().identity.clone());
        data
    })
}

pub fn run(opts: Options) -> ExitCode {
    if let Some(id) = &opts.managed_review {
        let (Some(profile), Some(dir)) = (&opts.connection.profile, &opts.inbox) else {
            return ExitCode::from(2);
        };
        return proposal::run(profile, dir, id, opts.once);
    }
    if opts.network {
        let Some(name) = opts.connection.profile.as_deref() else {
            return ExitCode::from(2);
        };
        return network::run(name, opts.once, opts.draft_template.zip(opts.draft_out));
    }
    if let (Some(job), Some(profile)) = (&opts.managed, &opts.connection.profile) {
        return managed::run(
            profile,
            managed::Subject::Job(job.clone()),
            opts.from.unwrap_or(0),
            opts.once,
            opts.by_device,
        );
    }
    if let (Some(id), Some(profile)) = (&opts.managed_stop, &opts.connection.profile) {
        return managed::run(
            profile,
            managed::Subject::Stop(id.clone()),
            0,
            opts.once,
            false,
        );
    }
    if let (Some(path), Some(file)) = (&opts.managed_draft, &opts.inventory) {
        return picker::run(path, file, &opts.select, opts.once);
    }
    if let Some(path) = &opts.invitation {
        return invitation::run(path, &opts);
    }
    if let Some(id) = &opts.display {
        let Some(name) = opts.connection.profile.as_deref() else {
            return ExitCode::from(2);
        };
        return display::run(name, id, opts.once);
    }
    if opts.services
        && opts
            .connection
            .profile
            .as_deref()
            .is_none_or(|name| local::Local::read(name, true).is_err())
    {
        eprintln!("hearth tui: local service status unavailable for this profile");
        return ExitCode::FAILURE;
    }
    if !opts.once {
        return match interactive::run(opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("hearth tui: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let data = opts.demo.map_or_else(
        || {
            load(
                &opts.connection,
                opts.inbox.as_deref(),
                opts.review.as_deref(),
                opts.services,
            )
        },
        Scene::data,
    );
    let start = data.start(opts.job.as_deref(), opts.review.as_deref(), &opts.start);
    let start = inventory::focus(&data, opts.device.as_deref(), opts.generation, start);
    let output = view::lines(&data, &start, opts.demo.is_some()).join("\n");
    if crate::remote::print(&(output + "\n")).is_err()
        || (opts.services && data.local.is_none())
        || (opts.devices && data.inventory.as_ref().is_none_or(|i| i.devices.is_none()))
        || start.page == Page::Missing
        || (opts.demo.is_none()
            && matches!(data.link, Link::Offline | Link::Denied | Link::Invalid))
        || ((opts.job.is_some() || opts.review.is_some()) && data.link == Link::Setup)
    {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
