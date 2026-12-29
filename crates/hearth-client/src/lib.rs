//! # hearth-client
//!
//! Everything a requester or worker needs to talk to a Guild's broker:
//!
//! - [`Client`] signs requests and calls the broker API,
//! - [`PeerClient`] does so for the broker of another Guild,
//! - [`Credentials`] reads and writes identity files,
//! - [`api`] and [`auth`] define the wire format shared with the broker.

pub mod api;
pub mod auth;
pub mod capacity;
mod client;
mod connection;
pub mod control;
mod credentials;
pub mod device;
pub mod display;
pub mod document;
pub mod introduction;
pub mod invitation;
pub mod managed;
mod peer;
pub mod scoped;

pub use client::Client;
pub use connection::ClientError;
pub use credentials::{Credentials, CredentialsError, create_broker_key, load_broker_key};
pub use peer::PeerClient;
pub use reqwest::StatusCode;
