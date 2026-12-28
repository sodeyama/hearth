use super::{render, store};
use chrono::Utc;
use clap::{Args, Subcommand};
use hearth_cli::setup::{
    error::Result,
    lifecycle,
    sharing::{self, Mode, Request},
};
use serde_json::Value;
use std::process::ExitCode;

#[derive(Debug, Args)]
pub struct Local {
    #[arg(
        long,
        help = "Local worker profile. No network access or member key required."
    )]
    profile: String,
    #[arg(long, help = "Write one versioned JSON response.")]
    json: bool,
}

#[derive(Debug, Subcommand)]
pub enum Sharing {
    #[command(
        about = "Read the current local stop barrier and the supervised check. A stale observation is unconfirmed."
    )]
    Status {
        #[command(flatten)]
        local: Local,
        #[arg(
            long,
            help = "Look up an earlier local stop or check by its 32-digit lowercase hex ID."
        )]
        request_id: Option<String>,
    },
    #[command(
        about = "Close the local slot. Finish waits for the current check. Now persists an emergency lock and interrupts it. Query status for confirmation."
    )]
    Stop {
        #[command(flatten)]
        local: Local,
        #[arg(
            long,
            value_enum,
            help = "Choose intake, finish or now. Legacy workers and other profiles are unaffected."
        )]
        mode: Mode,
        #[arg(
            long,
            help = "New 32-digit lowercase hex ID. Reuse the same mode and ID on retry. Generated if omitted."
        )]
        request_id: Option<String>,
    },
    #[command(
        about = "Clear the exact local emergency lock. Never starts work or cancels a remote stop."
    )]
    Unlock {
        #[command(flatten)]
        local: Local,
        #[arg(
            long,
            help = "Current emergency_lock from sharing status. Check pending exits first."
        )]
        lock: String,
    },
    #[command(
        about = "Queue one fixed, local process check for a running supervisor. No GPU, incoming work, member credential or lease."
    )]
    Check {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Current worker supervisor instance from sharing status.")]
        instance: String,
        #[arg(long, help = "Current local profile revision.")]
        if_revision: u32,
        #[arg(
            long,
            help = "Current stop barrier. Older checks never start after a stop."
        )]
        barrier: u32,
        #[arg(
            long,
            help = "New 32-digit lowercase hex ID to retain for retries and status."
        )]
        request_id: String,
    },
}

impl Sharing {
    pub fn run(self) -> ExitCode {
        let local = match &self {
            Self::Stop { local, .. }
            | Self::Unlock { local, .. }
            | Self::Status { local, .. }
            | Self::Check { local, .. } => local,
        };
        render(self.apply(&local.profile), local.json)
    }
    fn apply(&self, name: &str) -> Result<Value> {
        let mut s = store::Store::open(&store::home()?, false)?;
        lifecycle::owner_clock(
            &mut s,
            name,
            || Utc::now().timestamp(),
            |ctx| match self {
                Self::Status { request_id, .. } => sharing::status(ctx, request_id.as_deref()),
                Self::Stop {
                    mode, request_id, ..
                } => {
                    let id = match request_id {
                        Some(id) => id.clone(),
                        None => store::id()?,
                    };
                    sharing::stop(ctx, *mode, &id)
                }
                Self::Unlock { lock, .. } => sharing::unlock(ctx, lock),
                Self::Check {
                    instance,
                    if_revision,
                    barrier,
                    request_id,
                    ..
                } => Request {
                    id: request_id,
                    instance,
                    revision: *if_revision,
                    barrier: *barrier,
                }
                .submit(ctx),
            },
        )
    }
}
