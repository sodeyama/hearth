use clap::Args;
use hearth_cli::setup::error::{Fault, Result};
use hearth_cli::setup::schema::Role;
use hearth_cli::setup::{diagnose, operation, roots, store};
use hearth_client::{Client, Credentials};
use serde_json::{Value, json};
use std::process::ExitCode;

use super::render;

#[derive(Debug, Args)]
pub struct Doctor {
    #[arg(
        long,
        help = "Diagnose the named local profile. No ambient connection overrides."
    )]
    profile: String,
    #[arg(long, help = "Limit checks to one configured role.")]
    role: Option<Role>,
    #[arg(long,requires_all=["expect_broker","expect_guild"],help="Send one signed console membership check. No lease, publication or model request.")]
    connect: bool,
    #[arg(
        long,
        requires = "connect",
        help = "Independently verified HTTPS URL. Plain HTTP only to a literal loopback address."
    )]
    expect_broker: Option<String>,
    #[arg(
        long,
        requires = "connect",
        help = "Verified home Guild domain of the console identity."
    )]
    expect_guild: Option<String>,
    #[arg(long, help = "Return structured status and next decisions.")]
    json: bool,
}

impl Doctor {
    pub fn run(self) -> ExitCode {
        render(self.inspect(), self.json)
    }

    fn inspect(&self) -> Result<Value> {
        let store = store::Store::open(&store::home()?, false)?;
        let (revision, profile) = operation::current(&store, &self.profile)?;
        roots::isolated(&store.conn, &store.root, &self.profile, &profile)?;
        let mut checks = diagnose::checks(&profile, self.role)?;
        let observed = diagnose::observations(
            &store.conn,
            &self.profile,
            revision,
            chrono::Utc::now().timestamp(),
            &mut checks,
        )?;
        if let Some(row) = checks.iter_mut().find(|c| c["role"] == "controller") {
            let verified = profile
                .resolved(&roots::base(&store.root, &self.profile))
                .and_then(|p| p.guild())
                .and_then(|cfg| {
                    roots::controller_key(&cfg, profile.get("controller.device_control") == true)
                });
            row["startup_blocked"] = verified.is_err().into();
            if verified.is_err() && profile.get("controller.domain").is_string() {
                row["next_action"] = "check_controller_storage_and_key".into();
            }
        }
        if self.connect {
            let console = checks
                .iter_mut()
                .find(|c| c["role"] == "console")
                .ok_or(Fault::Input("role"))?;
            if console["credential"] != "present_unverified" {
                return Err(Fault::Unavailable);
            }
            let url = profile.get("console.broker");
            let url = url.as_str().ok_or(Fault::InvalidResponse)?;
            if Some(url) != self.expect_broker.as_deref() {
                return Err(Fault::Conflict);
            }
            let path = profile.get("console.identity");
            let path = std::path::Path::new(path.as_str().ok_or(Fault::Unavailable)?);
            let guild = self
                .expect_guild
                .as_deref()
                .ok_or(Fault::Input("expect_guild"))?;
            let suspended = probe(url, path, guild)?;
            if operation::current(&store, &self.profile)?.0 != revision {
                return Err(Fault::Conflict);
            }
            console["state"] = if suspended { "suspended" } else { "connected" }.into();
            console["next_action"] = if suspended {
                "contact_guild_operator"
            } else {
                "open_console"
            }
            .into();
            console["membership"] = "confirmed".into();
        }
        Ok(
            json!({"profile":self.profile,"target":store.installation,"revision":revision,
            "services_observed":observed,"network_checked":self.connect,"os":std::env::consts::OS,"architecture":std::env::consts::ARCH,
            "version":env!("CARGO_PKG_VERSION"),"checks":checks,"intake":"off"}),
        )
    }
}

fn probe(base: &str, path: &std::path::Path, guild: &str) -> Result<bool> {
    let url = url::Url::parse(base).map_err(|_| Fault::Input("expect_broker"))?;
    if url.scheme() != "https"
        && !matches!(url.host(),
            Some(url::Host::Ipv4(ip))if ip.is_loopback()
        )
        && !matches!(url.host(),Some(url::Host::Ipv6(ip))if ip.is_loopback())
    {
        return Err(Fault::Unavailable);
    }
    let key = Credentials::load(path).map_err(|_| Fault::Unavailable)?;
    if key.identity.guild_domain != guild {
        return Err(Fault::Conflict);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let client = Client::new(base, key).map_err(|_| Fault::Unavailable)?;
        let member = crate::machine::bounded(client.own_balance())
            .await
            .map_err(|e| match e {
                crate::machine::Failure::Unavailable => Fault::Unavailable,
                crate::machine::Failure::Offline => Fault::Offline,
                _ => Fault::InvalidResponse,
            })?;
        if Credentials::load(path)
            .map_err(|_| Fault::Unavailable)?
            .identity
            != client.credentials().identity
        {
            return Err(Fault::Conflict);
        }
        Ok(member.suspended)
    })
}
