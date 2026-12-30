mod pins;

use crate::machine::{self, Failure};
use clap::{Args, Subcommand};
use hearth_client::{
    Credentials,
    introduction::{self, Application, Decision, Guild, Record, Signed},
};
use serde_json::{Value, json};
use std::{path::PathBuf, process::ExitCode};

#[derive(Debug, Args)]
pub struct Join {
    #[command(subcommand)]
    action: Action,
    #[arg(long, global = true, help = "Print one versioned JSON object.")]
    json: bool,
}

#[derive(Debug, Args)]
struct Pin {
    #[arg(long, help = "Existing private identity. Never send this file.")]
    identity: PathBuf,
    #[arg(
        long,
        required_unless_present = "pins_stdin",
        help = "Public broker key checked with the operator independently."
    )]
    broker_key: Option<String>,
    #[arg(
        long,
        conflicts_with = "broker_key",
        help = "Read checked guild and broker_key as a JSON object on stdin (8 KiB). Only plan also requires partners. See hearth -h."
    )]
    pins_stdin: bool,
}

#[derive(Debug, Subcommand)]
enum Action {
    #[command(
        about = "Preview the identity and its audience without signing or contacting a broker."
    )]
    Plan {
        #[command(flatten)]
        pin: Pin,
        #[arg(
            long,
            value_name = "DOMAIN=KEY",
            conflicts_with_all = ["no_partners", "pins_stdin"],
            required_unless_present_any = ["no_partners", "pins_stdin"],
            help = "Repeat for every current partner, including those closing."
        )]
        partner: Vec<String>,
        #[arg(
            long,
            conflicts_with_all = ["partner", "pins_stdin"],
            help = "The operator confirmed the Guild has no partners."
        )]
        no_partners: bool,
        #[arg(long, help = "Create a new unsigned application to review.")]
        out: PathBuf,
    },
    #[command(about = "Sign the exact reviewed application for private delivery to the operator.")]
    Sign {
        #[command(flatten)]
        pin: Pin,
        #[arg(long)]
        plan: PathBuf,
        #[arg(long, help = "Reference returned by plan after checking all terms.")]
        approve: String,
        #[arg(
            long,
            help = "Create a new signed public application. Keep your key private."
        )]
        out: PathBuf,
    },
    #[command(about = "Verify a signed decision. This does not check live membership.")]
    Verify {
        #[command(flatten)]
        pin: Pin,
        #[arg(long)]
        application: PathBuf,
        #[arg(long)]
        decision: PathBuf,
    },
}

impl Action {
    fn perform(self, now: i64) -> Result<Value, Failure> {
        let pin = match &self {
            Self::Plan { pin, .. } | Self::Sign { pin, .. } | Self::Verify { pin, .. } => pin,
        };
        if pin.pins_stdin
            && !pin
                .identity
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= hearth_client::document::LIMIT as u64)
        {
            return Err(Failure::Unavailable);
        }
        let owner = Credentials::load(&pin.identity).map_err(|_| Failure::Unavailable)?;
        let (home, mut audience) = pin.home(
            owner.identity.guild_domain,
            matches!(&self, Self::Plan { .. }),
        )?;
        let handle = owner.identity.handle;
        let member_key = owner.identity.public_key;
        match self {
            Self::Plan { partner, out, .. } => {
                for p in partner {
                    let (domain, key) = p.split_once('=').ok_or(Failure::Input)?;
                    audience.push(Guild {
                        domain: domain.to_owned(),
                        key: key.to_owned(),
                    });
                }
                audience.sort_by(|a, b| a.domain.cmp(&b.domain));
                let mut nonce = [0; 16];
                getrandom::fill(&mut nonce).map_err(|_| Failure::Unavailable)?;
                let id = hex::encode(nonce);
                let app = Application {
                    id,
                    home,
                    handle,
                    member_key,
                    audience,
                    issued: now,
                    expires: now.checked_add(introduction::DAY).ok_or(Failure::Input)?,
                };
                if !app.valid() {
                    return Err(Failure::Input);
                }
                introduction::create(&out, &app).map_err(|_| Failure::Unavailable)?;
                Ok(
                    json!({"ok":true,"state":"unsigned","reference":app.reference(),"application":app,
                    "notice":"The Guild keeps the signed application, handle, public key, audience and decision even if declined. If approved, it keeps your account history. Listed partners may learn your handle and key. Publish results under an approved open license. Membership cannot make public inputs or published work private. Joining does not enable sharing."}),
                )
            }
            Self::Sign {
                plan, approve, out, ..
            } => {
                let app: Application = introduction::read(&plan).map_err(|_| Failure::Input)?;
                if !app.valid()
                    || !app.live(now)
                    || app.home != home
                    || app.handle != handle
                    || app.member_key != member_key
                    || app.reference() != approve
                {
                    return Err(Failure::Input);
                }
                let signed = app.sign(&owner.key).map_err(|_| Failure::Input)?;
                introduction::create(&out, &signed).map_err(|_| Failure::Unavailable)?;
                Ok(json!({"ok":true,"state":"signed","reference":approve,
                    "notice":"Send only the signed application over an authenticated private channel. No membership has been granted."}))
            }
            Self::Verify {
                application,
                decision,
                ..
            } => {
                let app: Signed<Application> =
                    introduction::read(&application).map_err(|_| Failure::Input)?;
                let reply: Signed<Decision> =
                    introduction::read(&decision).map_err(|_| Failure::InvalidResponse)?;
                if app.body.handle != handle || !reply.matches(&app, &home, &member_key, now) {
                    return Err(Failure::InvalidResponse);
                }
                Ok(
                    json!({"ok":true,"state":"verified_decision","reference":reply.body.application,
                    "decision":reply.body.choice,"decided":reply.body.decided,
                    "notice":"Historical decision only. Check current access with your broker. No device or service was started."}),
                )
            }
        }
    }
}

pub fn run(cmd: Join) -> ExitCode {
    let result = cmd.action.perform(chrono::Utc::now().timestamp());
    match result {
        Ok(value) if cmd.json => machine::result(value),
        Ok(value) => {
            if let Some(a) = value.get("application") {
                println!("Guild {}  broker {}", a["home"]["domain"], a["home"]["key"]);
                println!("Applicant {}  key {}", a["handle"], a["member_key"]);
                println!("Partner domains and keys: {}", a["audience"]);
                println!("Expires at Unix second {}", a["expires"]);
            }
            if let Some(d) = value.get("decision") {
                println!("Decision: {d} at Unix second {}", value["decided"]);
            }
            println!("{}", value["notice"].as_str().unwrap_or_default());
            println!(
                "Reference: {}",
                value["reference"].as_str().unwrap_or_default()
            );
            ExitCode::SUCCESS
        }
        Err(err) if cmd.json => err.exit(),
        Err(err) => {
            eprintln!(
                "hearth join: {}. Check the pinned keys, audience, reference, clock and file paths. Output paths must be new.",
                err.code()
            );
            ExitCode::FAILURE
        }
    }
}
