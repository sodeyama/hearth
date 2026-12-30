use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

pub mod invite;

#[derive(Debug, Parser)]
#[command(
    name = "hearthd",
    version,
    about = "Run a Hearth Guild or contribute a machine to one."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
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
    #[command(
        about = "Manage offline introductions. No listing, compute or ledger access is granted."
    )]
    Invite(invite::Invite),
    /// Get to know other Guilds.
    #[command(subcommand)]
    Peer(PeerCommand),
    /// Decide about reported publications that the broker could not confirm.
    #[command(subcommand)]
    Publication(PublicationCommand),
}

#[derive(Debug, Args)]
pub struct GuildArgs {
    /// Path to the Guild configuration.
    #[arg(long, default_value = "guild.toml")]
    pub config: PathBuf,
}

#[derive(Debug, Subcommand)]
pub enum RuntimeCommand {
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
pub enum MemberCommand {
    #[command(about = "Print the current Guild key and partner list for an applicant.")]
    Audience(GuildArgs),
    #[command(about = "Inspect a signed application locally without registering the applicant.")]
    Review {
        #[command(flatten)]
        guild: GuildArgs,
        #[arg(long)]
        application: PathBuf,
    },
    #[command(about = "Decide an application while this controller is offline.")]
    Decide {
        #[command(flatten)]
        guild: GuildArgs,
        #[arg(long)]
        application: PathBuf,
        #[arg(long, help = "Exact application reference from member review.")]
        confirm: String,
        #[arg(
            long,
            conflicts_with = "decline",
            required_unless_present = "decline",
            help = "Approve this handle after independently checking its owner and key."
        )]
        verified_handle: Option<String>,
        #[arg(long, conflicts_with = "verified_handle")]
        decline: bool,
        #[arg(
            long,
            help = "New file for the signed decision. Repeat with a fresh path to recover it."
        )]
        out: PathBuf,
    },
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
pub enum PeerCommand {
    #[command(
        about = "Count potential home auditors for one primary shard, without making an assignment. Operator only."
    )]
    AuditPool {
        #[command(flatten)]
        guild: GuildArgs,
        #[arg(value_name = "JOB", help = "Full job ID in this requesting Guild.")]
        job: String,
        #[arg(long, help = "Zero-based index of the shard to inspect.")]
        shard: u32,
        #[arg(long, help = "Print one versioned local report with counts only.")]
        json: bool,
    },
    /// Print the public key of this Guild's broker, for the operators of others. Creates
    /// the key if there is none.
    Key(GuildArgs),
    /// List peers, open work, cases, both accounts and earnings per member.
    List(GuildArgs),
    /// List pending publications and cases. Give a job ID for the report and parts.
    Publications {
        #[command(flatten)]
        guild: GuildArgs,
        domain: String,
        job_id: Option<String>,
        /// Ask the peer again and check the file if automatic checks are enabled.
        #[arg(long, requires = "job_id")]
        refresh: bool,
    },
    /// Decide the report shown by peer publications, or close its case.
    DecidePublication {
        #[command(flatten)]
        guild: GuildArgs,
        domain: String,
        job_id: String,
        version: u64,
        #[arg(value_enum)]
        decision: Decision,
    },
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
    /// Recheck a refuted text or score. Read the saved account and score the entire shard.
    Check {
        #[command(flatten)]
        guild: GuildArgs,
        /// Lease ID in a refuted entry of the peer's account.
        lease: String,
        /// Local runtimes, memory and data directory. The identity file is not read.
        #[arg(long, default_value = "worker.toml")]
        worker: PathBuf,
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

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Decision {
    Confirm,
    Reject,
    CloseCase,
}

#[derive(Debug, Subcommand)]
pub enum PublicationCommand {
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
