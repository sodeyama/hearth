//! `hearthd`: run a Guild's broker, administer it, or contribute a machine.

use std::error::Error;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use chrono::Utc;
use clap::{Args, Parser, Subcommand};
use hearth_client::api::JobStatus;
use hearth_core::Identity;
use hearth_daemon::{
    Broker, CaseFile, ForeignJob, GuildConfig, MlxRuntime, PeerBroker, RunnerKind, VllmRuntime,
    Worker, WorkerConfig, create_missing_broker_key, serve,
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "hearthd",
    version,
    about = "Run a Hearth Guild or contribute a machine to one."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the Guild's broker.
    Broker(GuildArgs),
    /// Contribute this machine to a Guild.
    Worker {
        /// Path to the worker configuration.
        #[arg(long, default_value = "worker.toml")]
        config: PathBuf,
        /// Exit once the broker has nothing left for this worker.
        #[arg(long)]
        drain: bool,
    },
    /// Manage the runtimes that a worker can offer.
    #[command(subcommand)]
    Runtime(RuntimeCommand),
    /// Manage who the Guild vouches for.
    #[command(subcommand)]
    Member(MemberCommand),
    /// Get to know other Guilds.
    #[command(subcommand)]
    Peer(PeerCommand),
    /// Decide about reported publications that the broker could not confirm.
    #[command(subcommand)]
    Publication(PublicationCommand),
}

#[derive(Debug, Args)]
struct GuildArgs {
    /// Path to the Guild configuration.
    #[arg(long, default_value = "guild.toml")]
    config: PathBuf,
}

#[derive(Debug, Subcommand)]
enum RuntimeCommand {
    /// Print the references of the runtimes in this build.
    List,
    /// Install the runtimes that a worker's configuration lists. Needs `uv` for
    /// `mlx-lm`, and `docker` for `vllm`.
    Install {
        /// Path to the worker configuration.
        #[arg(long, default_value = "worker.toml")]
        config: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum MemberCommand {
    /// Vouch for a new member.
    Add {
        #[command(flatten)]
        guild: GuildArgs,
        /// Verifiable handle, such as `github:alice`.
        handle: String,
        /// Public key printed by `hearth keygen`.
        public_key: String,
    },
    /// List members with their balance and open cases.
    List(GuildArgs),
    /// Show which results of a member others contradicted, and which were not audited.
    Cases {
        #[command(flatten)]
        guild: GuildArgs,
        /// Handle of the member.
        handle: String,
    },
    /// Lift a suspension and close all cases, after a look at what went wrong.
    Reinstate {
        #[command(flatten)]
        guild: GuildArgs,
        /// Handle of the member.
        handle: String,
    },
}

#[derive(Debug, Subcommand)]
enum PeerCommand {
    /// Print the public key of this Guild's broker, for the operators of others. Creates
    /// the key if there is none.
    Key(GuildArgs),
    /// List peers, open work, cases, both accounts and earnings per member.
    List(GuildArgs),
    /// Check and save the next pages of a peer's account until it has no more.
    Sync {
        #[command(flatten)]
        guild: GuildArgs,
        /// Domain of the other Guild.
        domain: String,
    },
    /// Print the last verified key and account, then its entries, one JSON value
    /// per line. Works offline, including after a peering ends.
    Account {
        #[command(flatten)]
        guild: GuildArgs,
        /// Domain of the other Guild.
        domain: String,
    },
    /// Forgive some delivered work. Neither account nor any member balance changes.
    WriteOff {
        #[command(flatten)]
        guild: GuildArgs,
        /// Domain of the other Guild.
        domain: String,
        /// Positive amount of work in NCU.
        ncu: f64,
    },
    /// Show which results of a peer members contradicted, and which were not audited.
    Cases {
        #[command(flatten)]
        guild: GuildArgs,
        /// Domain of the other Guild.
        domain: String,
    },
    /// Let a worker of a peer go on, after a look at what went wrong. The peer has to earn
    /// trust again.
    CloseCase {
        #[command(flatten)]
        guild: GuildArgs,
        /// Domain of the other Guild.
        domain: String,
        /// Handle of the worker.
        handle: String,
    },
    /// Show which jobs of a peer this Guild could work on, and why not the others.
    Jobs {
        #[command(flatten)]
        guild: GuildArgs,
        /// Domain of the other Guild.
        domain: String,
    },
}

#[derive(Debug, Subcommand)]
enum PublicationCommand {
    /// List reported publications that are not decided yet.
    List(GuildArgs),
    /// Confirm that the artifact is public under its declared license.
    Confirm {
        #[command(flatten)]
        guild: GuildArgs,
        job_id: String,
    },
    /// Dismiss a report that does not hold up.
    Reject {
        #[command(flatten)]
        guild: GuildArgs,
        job_id: String,
    },
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<(), Box<dyn Error>> {
    let now = Utc::now();
    match command {
        Command::Broker(args) => run_broker(open(&args)?)?,
        Command::Worker { config, drain } => {
            let worker = Worker::from_config(&WorkerConfig::load(&config)?)?;
            run_worker(&worker, drain)?;
        }
        Command::Runtime(RuntimeCommand::List) => {
            for (name, runner) in [
                ("dry-run", RunnerKind::DryRun),
                ("mlx-lm", RunnerKind::MlxLm),
                ("vllm", RunnerKind::Vllm),
            ] {
                println!("{name}  {}", runner.reference());
            }
        }
        Command::Runtime(RuntimeCommand::Install { config }) => {
            let config = WorkerConfig::load(&config)?;
            for runtime in &config.runtimes {
                match runtime.runner {
                    RunnerKind::DryRun => continue,
                    RunnerKind::MlxLm => {
                        if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                            return Err("mlx-lm needs macOS on Apple silicon".into());
                        }
                        MlxRuntime::new(&config.data_dir).install()?;
                    }
                    RunnerKind::Vllm => {
                        if !cfg!(target_os = "linux") {
                            return Err("vllm needs Linux and an NVIDIA GPU".into());
                        }
                        VllmRuntime::new(&config.data_dir, config.vram_gb).install()?;
                    }
                }
                println!("installed {}", runtime.runner.reference());
            }
        }
        Command::Member(MemberCommand::Add {
            guild,
            handle,
            public_key,
        }) => {
            let broker = open(&guild)?;
            let identity = Identity::new(handle, &broker.config().domain, public_key);
            let member_id = identity.canonical_id();
            broker.add_member(identity, now)?;
            println!("vouching for {member_id}");
        }
        Command::Member(MemberCommand::List(guild)) => {
            for member in open(&guild)?.members(now)? {
                println!(
                    "{}  balance={:.2} reserved={:.2} open_cases={}{}",
                    member.member_id,
                    member.balance_ncu,
                    member.reserved_ncu,
                    member.open_cases,
                    if member.suspended { "  SUSPENDED" } else { "" }
                );
            }
        }
        Command::Member(MemberCommand::Cases { guild, handle }) => {
            let broker = open(&guild)?;
            let member_id = format!("{handle}@{}", broker.config().domain);
            print_cases(&member_id, &broker.case_file(&member_id)?);
        }
        Command::Member(MemberCommand::Reinstate { guild, handle }) => {
            let broker = open(&guild)?;
            let member_id = format!("{handle}@{}", broker.config().domain);
            broker.reinstate_member(&member_id)?;
            println!("reinstated {member_id}");
        }
        Command::Peer(PeerCommand::Key(args)) => {
            let config = GuildConfig::load(&args.config)?;
            let key = create_missing_broker_key(&config.data_dir)?;
            println!("{}", key.public_key());
        }
        Command::Peer(PeerCommand::List(guild)) => {
            let broker = open(&guild)?;
            for peer in &broker.config().peers {
                let status = broker.peer_status(&peer.domain)?;
                println!(
                    "{}  open_shards={}/{}  cases={}  owed={} NCU{}",
                    peer.domain,
                    status.open_shards,
                    peer.max_open_shards,
                    status.open_cases,
                    status.owed_ncu,
                    if peer.closing { "  CLOSING" } else { "" }
                );
                if let Some((number, total)) = status.received {
                    println!("  account={number}  promised_by_peer={total} NCU");
                }
                if status.working > 0 || status.delivered_ncu > 0.0 {
                    println!(
                        "  working={}  held={} NCU  delivered={} NCU  written_off={} NCU",
                        status.working,
                        status.held_ncu,
                        status.delivered_ncu,
                        status.written_off_ncu
                    );
                }
                for (member, ncu) in status.earnings {
                    println!("  {member}  earned={ncu} NCU");
                }
            }
        }
        Command::Peer(PeerCommand::Sync { guild, domain }) => {
            let broker = Arc::new(open(&guild)?);
            let peer = PeerBroker::new(broker.config(), &domain)?;
            let end = tokio::runtime::Runtime::new()?
                .block_on(peer.sync_account(&broker))
                .map_err(|err| printable(&err.to_string()))?;
            println!(
                "{domain}  account={}  promised_by_peer={} NCU",
                end.number, end.total_ncu
            );
        }
        Command::Peer(PeerCommand::Account { guild, domain }) => {
            print_account(&open(&guild)?, &domain)?;
        }
        Command::Peer(PeerCommand::WriteOff { guild, domain, ncu }) => {
            let credit = open(&guild)?.write_off(&domain, ncu)?;
            println!("{domain}  written_off={} NCU", credit.written_off_ncu);
        }
        Command::Peer(PeerCommand::Cases { guild, domain }) => {
            print_cases(&domain, &open(&guild)?.peer_case_file(&domain)?);
        }
        Command::Peer(PeerCommand::CloseCase {
            guild,
            domain,
            handle,
        }) => {
            open(&guild)?.close_peer_case(&domain, &handle)?;
            println!("closed the case against {handle}@{domain}");
        }
        Command::Peer(PeerCommand::Jobs { guild, domain }) => {
            let config = GuildConfig::load(&guild.config)?;
            print_foreign_jobs(&PeerBroker::new(&config, &domain)?)?;
        }
        Command::Publication(PublicationCommand::List(guild)) => {
            open(&guild)?
                .claimed_publications()?
                .iter()
                .for_each(print_job);
        }
        Command::Publication(PublicationCommand::Confirm { guild, job_id }) => {
            print_job(&open(&guild)?.confirm_publication(&job_id, now)?);
        }
        Command::Publication(PublicationCommand::Reject { guild, job_id }) => {
            print_job(&open(&guild)?.reject_publication(&job_id)?);
        }
    }
    Ok(())
}

fn open(args: &GuildArgs) -> Result<Broker, Box<dyn Error>> {
    Ok(Broker::open(GuildConfig::load(&args.config)?)?)
}

fn print_cases(holder: &str, file: &CaseFile) {
    println!("{holder}  open_cases={}", file.open_cases);
    for (handle, since) in &file.workers {
        println!("  open since {}: {handle}", since.format("%F %R"));
    }
    for verdict in &file.lost {
        println!(
            "  {}  job {} shard {}: {} {} {}{}",
            verdict.handed_in_at.format("%F %R"),
            verdict.job_id,
            verdict.shard_index,
            if verdict.is_undecided {
                "no verdict, but members contradict"
            } else {
                "others contradict"
            },
            if verdict.scored {
                "the score of"
            } else {
                "the result"
            },
            verdict.output_sha256,
            if verdict.worker_id == holder {
                String::new()
            } else {
                format!(" by {}", verdict.worker_id)
            },
        );
    }
    for (job_id, results) in &file.unaudited {
        println!("  job {job_id}: {results} results that were not audited");
    }
}

/// An account can outgrow memory. Stream its entries, including evidence, up
/// to the signed number even if another visit is in progress.
fn print_account(broker: &Broker, domain: &str) -> Result<(), Box<dyn Error>> {
    let (key, account) = broker.received_account(domain)?.ok_or("no saved account")?;
    let header = serde_json::json!({"public_key": key, "account": account});
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(out, "{header}")?;
    for number in 1..=account.number {
        let entry = broker.received_entry(domain, number)?;
        let json = serde_json::to_string(&entry)?;
        // JSON escapes line breaks and ESC. Escape other controls from the peer
        // as well, without changing the value a reader will verify.
        for unit in json.encode_utf16() {
            match unit {
                32..=126 => out.write_all(&[unit as u8])?,
                _ => write!(out, "\\u{unit:04x}")?,
            }
        }
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}

fn print_foreign_jobs(peer: &PeerBroker<'_>) -> Result<(), Box<dyn Error>> {
    tokio::runtime::Runtime::new()?.block_on(async {
        let jobs = peer.open_jobs().await;
        for status in jobs.map_err(|err| printable(&err.to_string()))? {
            let shards = status.shards;
            println!(
                "{}  open={}/{}",
                printable(&status.job_id),
                shards.open,
                shards.total
            );
            match peer.job(&status.job_id).await {
                Ok(job) => {
                    let ForeignJob {
                        requester,
                        manifest,
                        runtimes,
                    } = job;
                    println!("  name     {}", printable(&manifest.metadata.name));
                    println!("  by       {}", printable(&requester.canonical_id()));
                    println!("  work     {}", manifest.workload.primitive);
                    println!("  price    {} per shard", manifest.scheduling.ncu_per_shard);
                    println!("  runtimes {}", runtimes.join(" "));
                }
                Err(err) => {
                    let reason = printable(&err.to_string());
                    // Asking for more makes no sense if the peer does not answer.
                    if err.ends_visit() {
                        return Err(reason.into());
                    }
                    println!("  refused  {reason}");
                }
            }
        }
        Ok(())
    })
}

/// Text from another Guild. It must not move the cursor, look like output of ours, or
/// fill the screen.
fn printable(text: &str) -> String {
    const MAX_CHARS: usize = 500;
    let mut safe = String::new();
    for (i, c) in text.chars().enumerate() {
        if i == MAX_CHARS {
            safe.push('…');
            break;
        }
        match c {
            '\'' | '"' | '\\' => safe.push(c),
            _ => safe.extend(c.escape_debug()),
        }
    }
    safe
}

fn print_job(job: &JobStatus) {
    println!("{}  {} by {}", job.job_id, job.name, job.requester_id);
    println!("  escrow   {:?}", job.escrow.status);
    println!("  target   {}", job.escrow.publish_target);
    if let Some(claim) = &job.escrow.claim {
        println!("  revision {}", claim.revision);
        println!("  path     {}", claim.path);
        println!("  sha256   {}", claim.sha256);
    }
    if let Some(problem) = &job.escrow.problem {
        println!("  problem  {problem}");
    }
}

fn run_broker(broker: Broker) -> Result<(), Box<dyn Error>> {
    tokio::runtime::Runtime::new()?.block_on(async {
        let listener = TcpListener::bind(broker.config().listen).await?;
        tracing::info!(
            guild = broker.config().domain,
            address = %listener.local_addr()?,
            "broker is listening"
        );
        serve(Arc::new(broker), listener, shutdown_signal()).await?;
        tracing::info!("broker stopped");
        Ok(())
    })
}

fn run_worker(worker: &Worker, drain: bool) -> Result<(), Box<dyn Error>> {
    tokio::runtime::Runtime::new()?.block_on(async {
        let shutdown = CancellationToken::new();
        let signal = shutdown.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            tracing::info!("stopping; the current shard goes back to the broker");
            signal.cancel();
        });
        Ok(worker.run(&shutdown, drain).await?)
    })
}

/// Completes on Ctrl-C or, on Unix, SIGTERM.
async fn shutdown_signal() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                () = interrupt => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    interrupt.await;
}
