mod authorization;
mod download;
mod limits;
use crate::machine::{self, Failure};
use clap::{Args, Subcommand};
use hearth_client::{
    Credentials,
    document::{self, Record},
    introduction::Guild,
    managed::{Account, ScopeApproval, ScopeDraft},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Debug, Args)]
pub struct Options {
    #[arg(
        long,
        global = true,
        help = "Return one JSON object. Reviews contain recipient details. Prepared instructions have applied=false."
    )]
    json: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Args)]
struct Public {
    #[arg(help = "Exact UTF-8 v1alpha2 TOML file, up to 64 KiB.")]
    manifest: PathBuf,
    #[arg(
        long,
        help = "Registered handle and home domain, for example github:alice@lab.example."
    )]
    requester: String,
    #[arg(long, help = "Independently verified public key of that requester.")]
    member_key: String,
    #[arg(long, help = "Independently verified public key of that home Guild.")]
    broker_key: String,
}
impl Public {
    fn account(&self) -> Result<Account, Failure> {
        let (_, domain) = self.requester.rsplit_once('@').ok_or(Failure::Input)?;
        Ok(Account {
            guild: Guild {
                domain: domain.into(),
                key: self.broker_key.clone(),
            },
            member: self.requester.clone(),
            key: self.member_key.clone(),
        })
    }
}

#[derive(Debug, Subcommand)]
enum Action {
    #[command(
        about = "Test proposed provider limits offline. No account lookup, permission, profile change or reservation."
    )]
    Limits {
        #[arg(
            long,
            value_name = "FILE",
            help = "Version 1 JSON scenario, at most 8 KiB. Use - for piped stdin. See hearth -h for fields."
        )]
        input: PathBuf,
    },
    #[command(
        about = "Inspect a local manifest using public pins. No secret, network, signature or submission."
    )]
    Plan(Public),
    #[command(
        about = "Sign the exact file and reviewed controller pin offline. Requires the requester. Does not submit."
    )]
    Sign {
        #[arg(help = "Exact file previously reviewed with scope plan.")]
        manifest: PathBuf,
        #[arg(
            long,
            help = "Private requester credential. Never give this to a draft author."
        )]
        identity: PathBuf,
        #[arg(long, help = "Verified public key of the home Guild.")]
        broker_key: String,
        #[arg(long, help = "Full reviewed confirmation reference.")]
        confirm: String,
        #[arg(long, help = "Create a new private file containing both signatures.")]
        out: PathBuf,
    },
    #[command(
        about = "Check both signatures against the manifest and independent public pins. No submission."
    )]
    Verify {
        #[command(flatten)]
        request: Public,
        #[arg(long, help = "Separate approval record returned by scope sign.")]
        approval: PathBuf,
    },
    #[command(
        about = "Authorize staging of a reviewed job for one minute. Offline file only. Does not submit or run."
    )]
    PrepareStage(authorization::Authorization),
    #[command(
        about = "Prepare a one-minute closure for one exact stage. Does not contact a broker or stop a worker."
    )]
    PrepareClose(authorization::Withdrawal),
    #[command(
        about = "Prepare a one-minute request for a trial download. No network or publication."
    )]
    PrepareFetch(authorization::Authorization),
    #[command(
        about = "Match local bytes to a signed trial receipt using public pins. No secret, submission or publication."
    )]
    VerifyDownload(download::Check),
}

fn read(path: &Path) -> Result<String, Failure> {
    crate::draft::limited(path, 65536)
}

impl Action {
    fn perform(self) -> Result<Value, Failure> {
        let (draft, state) = match self {
            Self::Limits { input } => return limits::inspect(&input),
            Self::VerifyDownload(check) => return check.verify(),
            Self::PrepareStage(options) => return options.prepare(authorization::Operation::Stage),
            Self::PrepareFetch(options) => return options.prepare(authorization::Operation::Fetch),
            Self::PrepareClose(options) => return options.run(),
            Self::Plan(p) => {
                let data = ScopeDraft::preview(&read(&p.manifest)?, &p.account()?)
                    .ok_or(Failure::Input)?;
                (data, "unsigned")
            }
            Self::Sign {
                manifest,
                identity,
                broker_key,
                confirm,
                out,
            } => {
                let raw = read(&manifest)?;
                let author = Credentials::load(&identity).map_err(|_| Failure::Unavailable)?;
                let proof = ScopeApproval::approve(&raw, &author, &broker_key, &confirm)
                    .ok_or(Failure::Input)?;
                let draft = ScopeDraft::preview(&raw, &proof.review.body.requester)
                    .ok_or(Failure::Input)?;
                document::create(&out, &proof).map_err(|_| Failure::Unavailable)?;
                (draft, "signed")
            }
            Self::Verify { request, approval } => {
                let bytes = crate::draft::limited(&approval, document::LIMIT as u64)?;
                let doc: ScopeApproval =
                    document::decode(bytes.as_bytes()).map_err(|_| Failure::Input)?;
                let job = doc
                    .verify(&read(&request.manifest)?, &request.account()?)
                    .ok_or(Failure::Input)?;
                (job.draft().clone(), "verified")
            }
        };
        Ok(
            json!({"ok":true,"state":state,"reference":draft.review.reference(),"draft":draft,
            "applied":false,"submitted":false,"reserved":false,"live_eligibility_checked":false,
            "disclosure":"Writers, operators and assigned auditors may see the complete file and roster. The final artifact is public.",
            "audit":"Likelihood on every shard. Foreign writers require three independent eligible home auditors. Optional scoring destinations apply only to local writing.",
            "estimate":"Estimates include writing and ordinary audits. Additional audits and disputes can change the total.",
            "next":"Check all pins and file contents separately. Review prior obligations before replacing a job. Offline trial only."}),
        )
    }
}

pub fn run(opts: Options) -> ExitCode {
    match opts.action.perform() {
        Ok(report) if opts.json => machine::result(report),
        Ok(report) => {
            let Ok(body) = serde_json::to_string_pretty(&report) else {
                return ExitCode::FAILURE;
            };
            let mut safe = String::new();
            for c in body.chars() {
                if c == '\n' || c.is_ascii_graphic() || c == ' ' {
                    safe.push(c);
                } else {
                    safe.extend(c.escape_unicode());
                }
            }
            if crate::remote::print(&format!(
                "hearth   /   Offline member scope   /   No submission\n{safe}\n"
            ))
            .is_ok()
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) if opts.json => e.exit(),
        Err(e) => {
            eprintln!(
                "hearth scope: {}. Check the file, public pins, confirmation and output path.",
                e.code()
            );
            ExitCode::from(if e == Failure::Input { 2 } else { 3 })
        }
    }
}
