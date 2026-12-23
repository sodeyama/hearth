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
mod config;
mod http;
mod inputs;
mod mlx;
mod outputs;
mod runner;
mod sandbox;
mod store;
mod worker;

use std::io;

pub use broker::{Broker, BrokerError, OpenError};
pub use config::{BrokerPolicy, ConfigError, GuildConfig};
pub use http::{router, serve};
pub use inputs::{InputError, InputStore};
pub use mlx::{MlxRunner, MlxRuntime};
pub use outputs::OutputStore;
pub use runner::{DRY_RUN_RUNTIME, DryRunner, Runner, RunnerError, Running, ShardOutput};
pub use sandbox::Sandbox;
pub use worker::{RunnerKind, RuntimeConfig, Worker, WorkerConfig, WorkerError};

/// 128 random bits as hex, for identifiers that must not be guessable.
fn random_id() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|err| io::Error::other(err.to_string()))?;
    Ok(hex::encode(bytes))
}
