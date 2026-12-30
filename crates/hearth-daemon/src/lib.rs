//! # hearth-daemon
//!
//! The broker of a single Hearth Guild and the workers that serve it, as
//! specified in RFC-0002.
//!
//! [`Broker`] owns the Guild's state in SQLite and decides who runs what, when a
//! shard is verified, and who is paid. The rules for credit, escrow and
//! agreement come from `hearth-core`; this crate adds persistence and timing.
//!
//! [`Worker`] polls a broker for shards and executes them with a [`Runner`]. It
//! only ever starts runtimes its operator listed.

mod broker;
pub mod commands;
mod config;
mod container;
mod http;
mod inputs;
mod mlx;
mod outputs;
mod peers;
mod publication;
mod runner;
mod sandbox;
mod store;
mod text;
mod vllm;
pub mod watchdog;
mod worker;

use std::io;
use std::time::Duration;

pub use broker::{
    AuditPool, Broker, BrokerError, CaseFile, DueCheck, LostVerdict, OpenError, PeerCheck,
    PeerReport, PeerStatus, PublicationDecision, SignedRequest,
};
pub use broker::{ScopedOffer, ScopedPull};
pub use config::{BrokerPolicy, ConfigError, GuildConfig, PeerConfig};
pub use container::{Container, ContainerOptions, custody};
pub use http::{router, serve};
pub use inputs::{InputError, InputStore};
pub use mlx::MlxRuntime;
pub use outputs::OutputStore;
pub use peers::{
    ForeignJob, PeerBroker, PeerError, PeerWork, broker_key, create_missing_broker_key, printable,
};
pub use publication::{Publication, PublicationChecker};
pub use runner::{DRY_RUN_RUNTIME, DryRunner, Runner, RunnerError, Running, ShardScores};
pub use sandbox::Sandbox;
pub use store::GUILD_SCHEMA_VERSION;
pub use store::publications::{PeerPublication, PublicationState};
pub use text::attached::{ActiveContainer, ContainerReport, PreparedContainer};
#[cfg(target_os = "macos")]
pub use text::supervised::{ActiveWrite, LocalRun, MlxGuard, PreparedWrite};
pub use text::{Driver, TextRunner, TextRuntime};
pub use vllm::VllmRuntime;
pub use worker::{RunnerKind, RuntimeConfig, Worker, WorkerConfig, WorkerError};

const HTTP_TIMEOUT: Duration = Duration::from_secs(60);

fn create_guild_dir(path: &std::path::Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// A client for requests to public hosts. The timeouts apply to connecting and
/// to each pause of the server, so that large files are possible.
fn http_client(https_only: bool) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("hearthd/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(HTTP_TIMEOUT)
        .read_timeout(HTTP_TIMEOUT)
        // Large files redirect to a CDN, which must not downgrade to HTTP.
        .https_only(https_only)
        .build()
}

/// 128 random bits as hex, for identifiers that must not be guessable.
fn random_id() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|err| io::Error::other(err.to_string()))?;
    Ok(hex::encode(bytes))
}
