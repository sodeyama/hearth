//! # hearth-client
//!
//! Everything a requester or worker needs to talk to a Guild's broker:
//!
//! - [`Client`] signs requests and calls the broker API,
//! - [`Credentials`] reads and writes identity files,
//! - [`api`] and [`auth`] define the wire format shared with the broker.

pub mod api;
pub mod auth;
mod client;
mod connection;
mod credentials;

pub use client::Client;
pub use connection::ClientError;
pub use credentials::{Credentials, CredentialsError, create_broker_key, load_broker_key};
pub use reqwest::StatusCode;
