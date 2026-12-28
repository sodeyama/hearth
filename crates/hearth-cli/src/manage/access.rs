use super::render;
use clap::{Args, Subcommand};
use hearth_cli::setup::{
    error::{Fault, Result},
    grants::Rule,
    schema::Role,
    settings::Roles,
    store::{self, Store},
};
use serde_json::{Value, json};
use std::process::ExitCode;

#[derive(Debug, Args)]
pub struct Owner {
    #[arg(
        long,
        help = "One local profile. The owner keeps the private store on this host."
    )]
    pub profile: String,
    #[arg(long, help = "Return one versioned JSON response.")]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct Principal {
    #[command(flatten)]
    owner: Owner,
    #[arg(
        long,
        value_name = "UID",
        help = "Numeric UID of a separate, unprivileged local account. All its processes share this authority."
    )]
    principal: u32,
    #[arg(
        long,
        value_name = "DURATION",
        help = "Grant lifetime, for example 45s, 15m or 1h. Maximum one hour."
    )]
    ttl: String,
}

#[derive(Debug, Subcommand)]
pub enum Access {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[command(
        about = "Serve one grant in the foreground until expiry, revocation or Ctrl+C. The socket parent must be owned by you and protected against writes by others."
    )]
    Serve {
        #[command(flatten)]
        owner: Owner,
        #[arg(long, help = "ID returned by access grant or access bootstrap.")]
        grant: String,
        #[arg(
            long,
            help = "New absolute socket path in a directory reachable by the isolated account."
        )]
        socket: std::path::PathBuf,
    },
    #[command(
        about = "Permit a separate local principal to initialize a new profile once with safe defaults only."
    )]
    Bootstrap {
        #[command(flatten)]
        subject: Principal,
        #[arg(
            long,
            required = true,
            value_delimiter = ',',
            help = "Exact role set, separated by commas. No settings or service actions."
        )]
        role: Vec<Role>,
    },
    #[command(
        about = "Delegate one bounded integer setting in an existing profile. No access to keys or credentials."
    )]
    Grant {
        #[command(flatten)]
        subject: Principal,
        #[arg(long)]
        role: Role,
        #[arg(
            long,
            value_name = "KEY",
            help = "One delegable key from config schema."
        )]
        allow: String,
        #[arg(
            long,
            value_name = "MIN..MAX",
            help = "Inclusive bounds. A reset must also fall inside the bounds."
        )]
        range: String,
    },
    #[command(about = "List recent grants, their scope, expiry and status.")]
    List(Owner),
    #[command(about = "Revoke access, including permission to finish pending requests.")]
    Revoke {
        #[command(flatten)]
        owner: Owner,
        grant_id: String,
    },
    #[command(
        about = "Show the last 100 decisions for this profile from the bounded host log. No setting values."
    )]
    Audit(Owner),
}

fn duration(text: &str) -> Result<i64> {
    let (amount, unit) = text
        .split_at_checked(text.len().saturating_sub(1))
        .ok_or(Fault::Input("ttl"))?;
    let factor = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        _ => return Err(Fault::Input("ttl")),
    };
    amount
        .parse::<i64>()
        .ok()
        .and_then(|n| n.checked_mul(factor))
        .filter(|n| (1..=3600).contains(n))
        .ok_or(Fault::Input("ttl"))
}

fn bounds(text: &str) -> Result<(u32, u32)> {
    let (a, b) = text.split_once("..").ok_or(Fault::Input("range"))?;
    let parse = |s: &str| s.parse::<u32>().map_err(|_| Fault::Input("range"));
    Ok((parse(a)?, parse(b)?))
}

impl Access {
    pub fn run(self) -> ExitCode {
        let (owner, create) = match &self {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Self::Serve { owner, .. } => (owner, false),
            Self::Bootstrap { subject, .. } => (&subject.owner, true),
            Self::Grant { subject, .. } => (&subject.owner, false),
            Self::List(o) | Self::Audit(o) | Self::Revoke { owner: o, .. } => (o, false),
        };
        render(self.execute(&owner.profile, create), owner.json)
    }

    fn execute(&self, profile: &str, create: bool) -> Result<Value> {
        if !store::name_ok(profile) {
            return Err(Fault::Input("profile"));
        }
        let mut db = Store::open(&store::home()?, create)?;
        let now = chrono::Utc::now().timestamp();
        let (subject, rule) = match self {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Self::Serve { grant, socket, .. } => {
                return super::transport::serve(&mut db, profile, grant, socket);
            }
            Self::List(_) => return db.grants(profile, now),
            Self::Audit(_) => return db.audit(profile),
            Self::Revoke { grant_id, .. } => return db.revoke(profile, grant_id, now),
            Self::Bootstrap { subject, role } => {
                let roles: Roles = role.iter().copied().collect();
                if roles.len() != role.len() {
                    return Err(Fault::Input("role"));
                }
                (subject, Rule::Bootstrap { roles })
            }
            Self::Grant {
                subject,
                role,
                allow,
                range,
            } => {
                let (min, max) = bounds(range)?;
                (
                    subject,
                    Rule::Setting {
                        role: *role,
                        key: allow.clone(),
                        min,
                        max,
                    },
                )
            }
        };
        let permit = db.issue(
            profile,
            subject.principal,
            duration(&subject.ttl)?,
            rule,
            now,
        )?;
        Ok(
            json!({"grant":permit,"target":db.installation,"owner_uid":hearth_cli::setup::grants::owner_id()?}),
        )
    }
}
