//! `hearth`: validate and simulate manifests, and run jobs through a Guild.

mod agent;
mod draft;
mod help;
mod join;
mod machine;
mod manage;
mod managed;
mod network;
mod remote;
mod rollout;
mod scope;
mod selection;
mod tui;
mod watch;

use std::collections::BTreeMap;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;

use chrono::{Duration, Utc};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use hearth_core::{
    AuditMethod, EscrowStatus, EscrowTerms, FederationRouter, Guild, Identity, SecretKey,
    ShardReceipt, ShardSettlement, ShardStatus, ShardVerifier, load_manifest,
};

#[derive(Debug, Parser)]
#[command(
    name = "hearth",
    version,
    about = "Run and track open AI experiments with your Guild.",
    after_help = "Run hearth in a terminal to open your dashboard.\n\
                  Try hearth tui --demo idle for an offline example."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(flatten)]
    Manage(manage::Command),
    #[command(about = "Review, sign or verify an offline application to a known Guild.")]
    Join(join::Join),
    #[command(about = "Review private owner assignments. Managed GPU intake stays off.")]
    Managed(managed::Options),
    #[command(
        about = "See current capacity shared with this member through a pinned console profile."
    )]
    Network(Box<network::Options>),
    #[command(
        about = "Review a private roster and prepare signed instructions offline. No submission or work access."
    )]
    Scope(Box<scope::Options>),
    #[command(
        about = "Build an unsigned GSM-Hard experiment offline. No credentials, reservation or submission."
    )]
    Rollout(rollout::Options),
    /// Validate a Hearth AsyncJob manifest (.hearth.toml) against all protocol invariants.
    Validate {
        /// Path to the declarative TOML manifest file.
        manifest: PathBuf,
        #[arg(long, help = "Write a versioned JSON validation result.")]
        json: bool,
    },
    /// Run an end-to-end local simulation of federated guilds, spot-checking, and Openness Escrow.
    Simulate {
        /// Path to the declarative TOML manifest file.
        manifest: PathBuf,
    },
    #[command(flatten)]
    Remote(remote::RemoteCommand),
    #[command(about = "Follow one of your jobs as a stream of observations.")]
    Watch(watch::Watch),
    #[command(about = "Show the member dashboard.")]
    Tui(Box<tui::Options>),
    #[command(about = "Export a limited snapshot for one reader.")]
    Handoff(agent::Handoff),
    #[command(about = "Answer one tool request without opening a member connection.")]
    Agent(agent::Agent),
    #[command(about = "Serve the same restricted tools over MCP on standard input and output.")]
    Mcp(agent::Source),
}

fn main() -> ExitCode {
    if let Some(exit) = help::intercept() {
        return exit;
    }
    let parsed = if std::env::args_os().len() == 1
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
    {
        Cli::command().try_get_matches_from(["hearth", "tui"])
    } else {
        Cli::command().try_get_matches()
    };
    let (mut cli, matches) = match parsed
        .and_then(|m| Cli::from_arg_matches(&m).map(|cli| (cli, m)))
    {
        Ok(cli) => cli,
        Err(err)
            if err.use_stderr()
                && std::env::args_os()
                    .take_while(|a| a != "--")
                    .any(|a| a == "--json" || a == "--jsonl") =>
        {
            if matches!(
                std::env::args_os()
                    .nth(1)
                    .as_deref()
                    .and_then(std::ffi::OsStr::to_str),
                Some(
                    "config"
                        | "setup"
                        | "access"
                        | "approve"
                        | "operation"
                        | "operator"
                        | "doctor"
                        | "service"
                        | "sharing"
                        | "device"
                        | "devices"
                        | "display"
                )
            ) {
                return manage::failure(hearth_cli::setup::error::Fault::Input("arguments"), true);
            }
            return machine::Failure::Input.exit();
        }
        Err(err) => err.exit(),
    };
    if let Err(failure) = selection::resolve(&mut cli.command, &matches) {
        if std::env::args_os()
            .take_while(|a| a != "--")
            .any(|a| a == "--json" || a == "--jsonl")
        {
            return failure.exit();
        }
        eprintln!(
            "hearth: check the selected console profile and required arguments, including the handoff inbox"
        );
        return ExitCode::from(if failure == machine::Failure::Input {
            2
        } else {
            3
        });
    }
    match cli.command {
        Command::Manage(cmd) => manage::run(cmd),
        Command::Join(cmd) => join::run(cmd),
        Command::Managed(opts) => managed::run(opts),
        Command::Network(opts) => network::run(*opts),
        Command::Scope(opts) => scope::run(*opts),
        Command::Rollout(opts) => rollout::run(opts),
        Command::Watch(opts) => watch::run(opts),
        Command::Tui(opts) => tui::run(*opts),
        Command::Handoff(opts) => opts.run(),
        Command::Agent(opts) => agent::run(opts),
        Command::Mcp(opts) => agent::mcp::run(opts),
        Command::Validate {
            manifest,
            json: true,
        } => machine::validate(&manifest),
        Command::Validate { manifest, .. } => run_validate(&manifest),
        Command::Remote(remote::RemoteCommand::Status {
            connection,
            job_id,
            json: true,
        }) => machine::read(connection, machine::Query::Status(job_id)),
        Command::Remote(remote::RemoteCommand::Balance {
            connection,
            json: true,
        }) => machine::read(connection, machine::Query::Balance),
        Command::Simulate { manifest } => run_simulate(&manifest),
        Command::Remote(command) => match remote::run(command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
    }
}

fn run_validate(path: &PathBuf) -> ExitCode {
    let manifest = match load_manifest(path) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("[INVALID] {err}");
            return ExitCode::FAILURE;
        }
    };

    println!("[VALID] Hearth AsyncJob manifest passed all protocol invariants.");
    println!("  Job       : {}", manifest.metadata.name);
    println!(
        "  Author    : {} @ {}",
        manifest.metadata.author, manifest.metadata.guild
    );
    println!("  Primitive : {}", manifest.workload.primitive);
    println!(
        "  License   : {} -> {}",
        manifest.metadata.license, manifest.artifact.publish_target
    );
    println!(
        "  SpotCheck : {:.1}% peer audit rate",
        manifest.scheduling.spot_check_rate * 100.0
    );
    ExitCode::SUCCESS
}

/// Fixed keys for simulated participants. Never use these outside a simulation.
fn key(seed: u8) -> SecretKey {
    SecretKey::from_seed([seed; 32])
}

fn run_simulate(path: &PathBuf) -> ExitCode {
    let manifest = match load_manifest(path) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("[ERROR] {err}");
            return ExitCode::FAILURE;
        }
    };

    let now = Utc::now();

    // 1. Spin up two federated Guilds: a Tokyo OSS lab and an EU University circle.
    let mut guild_tokyo = Guild::new(&manifest.metadata.guild);
    let mut guild_zurich = Guild::new("guild.zurich-ml-circle.example");

    let requester = Identity::new(
        &manifest.metadata.author,
        &guild_tokyo.domain,
        key(1).public_key(),
    );
    let honest_worker = Identity::new(
        "domain:zurich-ml-circle.example/alice",
        &guild_zurich.domain,
        key(2).public_key(),
    );
    let rogue_worker = Identity::new(
        "domain:zurich-ml-circle.example/rogue-node",
        &guild_zurich.domain,
        key(3).public_key(),
    );
    let auditor = Identity::new(
        "orcid:0000-0002-1825-0097",
        &guild_tokyo.domain,
        key(4).public_key(),
    );

    if let Err(err) = guild_tokyo
        .vouch_member(requester.clone())
        .and_then(|()| guild_tokyo.vouch_member(auditor.clone()))
        .and_then(|()| guild_zurich.vouch_member(honest_worker.clone()))
        .and_then(|()| guild_zurich.vouch_member(rogue_worker.clone()))
    {
        eprintln!("[ERROR] {err}");
        return ExitCode::FAILURE;
    }

    guild_tokyo.peer_with(&guild_zurich.domain, 0.85, 100.0);

    // Seed requester with prior compute contributions earned 10 days ago (subject to decay).
    if let Err(err) = guild_tokyo.ledger.credit_verified_work(
        &requester.canonical_id(),
        40.0,
        now - Duration::days(10),
    ) {
        eprintln!("[ERROR] {err}");
        return ExitCode::FAILURE;
    }

    let mut router = FederationRouter::new([guild_tokyo, guild_zurich], 0.25);
    let tokyo_domain = manifest.metadata.guild.clone();
    let zurich_domain = "guild.zurich-ml-circle.example".to_string();

    println!("=== Hearth Federated Simulation (RFC-0001 / Rust) ===");
    println!(
        "Job: {} ({})",
        manifest.metadata.name, manifest.workload.primitive
    );
    println!(
        "Requester effective NCU (after 10d decay): {:.2} NCU",
        router.guilds[&tokyo_domain]
            .ledger
            .balance_of(&requester.canonical_id(), now)
    );

    // 2. Lock Openness Escrow collateral before dispatching shards.
    let escrow = match router
        .guilds
        .get_mut(&tokyo_domain)
        .expect("tokyo guild exists")
        .ledger
        .lock_openness_escrow(
            EscrowTerms {
                job_id: &manifest.metadata.name,
                requester_id: &requester.canonical_id(),
                collateral_ncu: 10.0,
                publish_target_uri: &manifest.artifact.publish_target,
                license: &manifest.metadata.license,
                publication_window_hours: manifest.artifact.publication_deadline_hours,
            },
            now,
        ) {
        Ok(e) => e.clone(),
        Err(err) => {
            eprintln!("[ERROR] {err}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "[ESCROW] Locked {:.2} NCU until open release at {}",
        escrow.locked_ncu, escrow.publish_target_uri
    );

    // The simulated outputs are digests only, so compare them exactly.
    let verifier = ShardVerifier::new(manifest.workload.runtimes.clone(), AuditMethod::Rerun);

    // 3. Shard #0: Honest worker on peered Guild passes spot-check verification.
    let shard0_primary = ShardReceipt {
        lease_id: "shard0_primary".to_string(),
        job_id: manifest.metadata.name.clone(),
        shard_index: 0,
        worker: honest_worker.clone(),
        runtime: manifest.workload.runtimes[0].clone(),
        output_sha256: "a".repeat(64),
        metrics: BTreeMap::new(),
        scores: vec![],
        signature: String::new(),
    }
    .signed(&key(2));
    let shard0_audit = ShardReceipt {
        lease_id: "shard0_audit".to_string(),
        job_id: manifest.metadata.name.clone(),
        shard_index: 0,
        worker: auditor.clone(),
        runtime: manifest.workload.runtimes[0].clone(),
        output_sha256: "a".repeat(64),
        metrics: BTreeMap::new(),
        scores: vec![],
        signature: String::new(),
    }
    .signed(&key(4));

    let status0 = match router.settle_shard(
        ShardSettlement {
            requester_guild: &tokyo_domain,
            requester_id: &requester.canonical_id(),
            primitive: manifest.workload.primitive,
            quoted_ncu: 2.5,
            primary: &shard0_primary,
            audit: Some(&shard0_audit),
        },
        &verifier,
        now,
    ) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("[ERROR] {err}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "[SHARD 0] {} | worker={} | earned=2.50 NCU | peer_trust={:.2}",
        status0.to_string().to_uppercase(),
        honest_worker.handle,
        router.guilds[&tokyo_domain].peers[&zurich_domain].trust_score
    );

    // 4. Shard #1: Rogue worker submits forged digest; spot-check slashes Guild trust.
    let shard1_forged = ShardReceipt {
        lease_id: "shard1_forged".to_string(),
        job_id: manifest.metadata.name.clone(),
        shard_index: 1,
        worker: rogue_worker.clone(),
        runtime: manifest.workload.runtimes[0].clone(),
        output_sha256: "f".repeat(64),
        metrics: BTreeMap::new(),
        scores: vec![],
        signature: String::new(),
    }
    .signed(&key(3));
    let shard1_audit = ShardReceipt {
        lease_id: "shard1_audit".to_string(),
        job_id: manifest.metadata.name.clone(),
        shard_index: 1,
        worker: auditor,
        runtime: manifest.workload.runtimes[0].clone(),
        output_sha256: "b".repeat(64),
        metrics: BTreeMap::new(),
        scores: vec![],
        signature: String::new(),
    }
    .signed(&key(4));

    let status1 = match router.settle_shard(
        ShardSettlement {
            requester_guild: &tokyo_domain,
            requester_id: &requester.canonical_id(),
            primitive: manifest.workload.primitive,
            quoted_ncu: 2.5,
            primary: &shard1_forged,
            audit: Some(&shard1_audit),
        },
        &verifier,
        now,
    ) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("[ERROR] {err}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "[SHARD 1] {} | worker={} | reward=0.00 NCU (withheld) | peer_trust slashed -> {:.2}",
        status1.to_string().to_uppercase(),
        rogue_worker.handle,
        router.guilds[&tokyo_domain].peers[&zurich_domain].trust_score
    );

    // 5. Publish open artifact and settle Openness Escrow.
    let settle_time = now + Duration::hours(6);
    let settled = match router
        .guilds
        .get_mut(&tokyo_domain)
        .expect("tokyo guild exists")
        .ledger
        .settle_openness_escrow(
            &manifest.metadata.name,
            "sha256:9876543210abcdef",
            settle_time,
        ) {
        Ok(e) => e.clone(),
        Err(err) => {
            eprintln!("[ERROR] {err}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "[SETTLE] Artifact published ({}) | escrow_settled={} | requester_balance={:.2} NCU",
        settled.published_digest.as_deref().unwrap_or("none"),
        settled.status == EscrowStatus::Settled,
        router.guilds[&tokyo_domain]
            .ledger
            .balance_of(&requester.canonical_id(), settle_time)
    );
    println!(
        "[SUMMARY] Honest worker balance: {:.2} NCU | Rogue worker balance: {:.2} NCU",
        router.guilds[&zurich_domain]
            .ledger
            .balance_of(&honest_worker.canonical_id(), now),
        router.guilds[&zurich_domain]
            .ledger
            .balance_of(&rogue_worker.canonical_id(), now)
    );

    if status0 == ShardStatus::Verified
        && status1 == ShardStatus::Disputed
        && settled.status == EscrowStatus::Settled
    {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
