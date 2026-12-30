mod access;
mod device;
mod doctor;
mod operator;
mod service;
mod sharing;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod transport;
mod write;

use std::io::{self, Write};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use std::path::{Path, PathBuf};

use hearth_cli::setup::error::Result;
use hearth_cli::setup::format::{self, Format};
use hearth_cli::setup::input;
use hearth_cli::setup::operation::{self, Operation};
use hearth_cli::setup::plan::Change;
use hearth_cli::setup::settings::{self, Roles};
use hearth_cli::setup::store::{self, Store};
use serde_json::Value;

use hearth_cli::setup::error::Fault;
use hearth_cli::setup::schema::{self, Role};
use serde_json::json;

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Run an offline Guild operation using this controller's current profile.")]
    Operator(operator::Options),
    #[command(
        subcommand,
        about = "Stop and inspect this machine's managed worker slot, even offline."
    )]
    Sharing(sharing::Sharing),
    #[command(
        subcommand,
        about = "Authorize a separate read-only screen for one experiment."
    )]
    Display(device::display::Screen),
    #[command(
        subcommand,
        about = "Approve, revoke and restrict private devices. Trusted local accounts only."
    )]
    Device(device::Action),
    #[command(about = "List this console member's private devices and last authenticated reports.")]
    Devices(device::Local),
    #[command(subcommand, about = "Run, monitor or stop an independent local role.")]
    Service(service::Service),
    #[command(
        subcommand,
        about = "Grant limited setup access to a separate local account. Owner session only."
    )]
    Access(access::Access),
    #[command(
        about = "Check prerequisites offline by default. A successful diagnosis can still contain blocked roles."
    )]
    Doctor(doctor::Doctor),
    #[command(
        subcommand,
        about = "Review and change typed settings for a controller, worker or console."
    )]
    Config(Config),
    #[command(
        subcommand,
        about = "Configure inactive roles on this host. No service, model installation or sharing."
    )]
    Setup(Setup),
    #[command(subcommand, about = "Look up a prior local configuration request.")]
    Operation(Receipt),
    #[command(
        about = "As trusted owner, approve exactly one protected plan after inspecting config diff --local. This does not apply it."
    )]
    Approve(Review),
}

#[derive(Debug, Subcommand)]
pub enum Config {
    #[command(flatten)]
    Write(write::WriteConfig),
    #[command(
        about = "List desired settings and their sources, redacting private references by default."
    )]
    List {
        #[command(flatten)]
        read: Read,
        #[arg(long, help = "Restrict to one role.")]
        role: Option<Role>,
    },
    #[command(about = "Read a single writable setting. Use the parent key for a collection.")]
    Get {
        #[command(flatten)]
        read: Read,
        key: String,
    },
    #[command(about = "Recheck the plan without applying it.")]
    Validate(Review),
    #[command(about = "Inspect a plan and its required approvals.")]
    Diff {
        #[command(flatten)]
        review: Review,
        #[arg(
            long,
            help = "Include private references for review on a trusted terminal."
        )]
        local: bool,
    },
    #[command(about = "Apply exactly one configuration plan. Setup plans use setup apply.")]
    Apply(Review),
    #[command(about = "Describe supported settings offline. Omit KEY to list every setting.")]
    Schema {
        key: Option<String>,
        #[arg(long, help = "Restrict to one role.")]
        role: Option<Role>,
        #[arg(long, help = "Write one versioned JSON response.")]
        json: bool,
    },
}

pub fn run(command: Command) -> ExitCode {
    match command {
        Command::Operator(opts) => opts.run(),
        Command::Service(cmd) => cmd.run(),
        Command::Sharing(cmd) => cmd.run(),
        Command::Display(screen) => screen.run(),
        Command::Device(cmd) => cmd.run(),
        Command::Devices(local) => local.list(),
        Command::Access(cmd) => cmd.run(),
        Command::Doctor(check) => check.run(),
        Command::Config(Config::Write(write)) => write.run(),
        Command::Operation(Receipt::Status { target, request_id }) => {
            target.run(Operation::Status { id: request_id })
        }
        Command::Setup(s) => s.run(),
        Command::Approve(r) => r.run(|ticket| Operation::Approve { ticket }),
        Command::Config(Config::List { read, role }) => read.show(None, role),
        Command::Config(Config::Get { read, key }) => read.show(Some(key), None),
        Command::Config(Config::Validate(r)) => r.run(|ticket| Operation::Validate { ticket }),
        Command::Config(Config::Diff { review, local }) => {
            review.run(|ticket| Operation::Diff { ticket, local })
        }
        Command::Config(Config::Apply(r)) => r.run(|ticket| Operation::Apply {
            ticket,
            setup: false,
        }),
        Command::Config(Config::Schema { key, role, json }) => describe(key, role, json),
    }
}
fn describe(key: Option<String>, role: Option<Role>, json: bool) -> ExitCode {
    let fields = schema::fields()
        .into_iter()
        .filter(|f| key.as_ref().is_none_or(|k| k == f.key) && role.is_none_or(|r| r == f.role))
        .collect::<Vec<_>>();
    if fields.is_empty() {
        return failure(Fault::Input("key"), json);
    }
    if json {
        return crate::machine::result(json!({"ok":true,"data":{
            "settings":schema::descriptions(&fields),"runtimes":schema::runners()
        }}));
    }
    match write_fields(&mut io::stdout().lock(), &fields) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

pub fn write_fields(w: &mut impl Write, fields: &[schema::Field]) -> io::Result<()> {
    writeln!(
        w,
        "Settings   (null = no default, [] in a key = an entry in the named array)"
    )?;
    for f in fields {
        writeln!(
            w,
            "  {}  {}  default={}  {}  {}{}{}",
            f.key,
            json!(f.kind).as_str().unwrap(),
            f.default,
            f.authority,
            f.activation,
            if f.private { "  private" } else { "" },
            if f.storage_only {
                "  preference only"
            } else {
                ""
            }
        )?;
        writeln!(w, "    {}", f.description)?;
        let limits = f.constraints();
        if limits != json!({}) {
            writeln!(
                w,
                "    Limits{}  {limits}",
                f.unit()
                    .map_or_else(String::new, |unit| format!(" ({unit})"))
            )?;
        }
        writeln!(
            w,
            "    Preview via config set. Reset via config unset {}. Verify via config get {} --effective.",
            f.setter, f.setter
        )?;
        writeln!(
            w,
            "    Approval={}  gate={}  precedence={}{}",
            json!(f.approval).as_str().unwrap(),
            f.gate(),
            f.precedence().join(" > "),
            if f.delegable {
                "  delegable within range"
            } else {
                ""
            }
        )?;
        if f.setter != f.key {
            writeln!(w, "    Set via {}.", f.setter)?;
        }
    }
    writeln!(w, "  Pinned runtimes: {}", schema::runners())
}

pub fn failure(err: Fault, json: bool) -> ExitCode {
    let (status, code, next) = err.code();
    if json {
        let _ = crate::machine::emit(json!({"ok":false,"error":err.object()}));
    } else {
        let detail = if let Fault::Input(field) = err {
            format!(" ({field})")
        } else {
            String::new()
        };
        eprintln!("hearth: {code}{detail}. {}.", next.replace('_', " "));
    }
    ExitCode::from(status)
}

#[derive(Debug, Args)]
pub struct Target {
    #[arg(long,requires_all=["owner_uid","grant"],value_name="SOCKET",help="Use the isolated configuration service. Never fall back to local authority.")]
    via: Option<PathBuf>,
    #[arg(
        long,
        requires = "via",
        help = "Verified UID of the trusted owner serving the socket."
    )]
    owner_uid: Option<u32>,
    #[arg(
        long,
        requires = "via",
        help = "Grant ID. The server independently checks the connecting OS account."
    )]
    grant: Option<String>,
    #[arg(
        long,
        help = "Explicit local profile name. Start with an ASCII letter or digit. Up to 64 letters, digits, dashes, dots or underscores."
    )]
    profile: String,
    #[arg(long, help = "Emit one versioned response. Never prompt.")]
    json: bool,
}

#[derive(Debug, Args)]
pub struct Preview {
    #[command(flatten)]
    target: Target,
    #[arg(
        long,
        help = "Require this base revision. Use 0 for a fresh installation of this profile."
    )]
    if_revision: Option<u32>,
    #[arg(
        long,
        help = "Write a new private file for review. Existing files are preserved."
    )]
    out: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct Review {
    #[command(flatten)]
    target: Target,
    #[arg(
        long,
        value_name = "FILE",
        help = "Read a reviewed plan. Use - for bounded JSON on stdin."
    )]
    plan: PathBuf,
}

#[derive(Debug, Args)]
pub struct Read {
    #[command(flatten)]
    target: Target,
    #[arg(
        long,
        help = "Include profile defaults. Runtime observations are null until confirmed."
    )]
    effective: bool,
    #[arg(
        long,
        help = "Show private references on this trusted terminal. Never gives key contents."
    )]
    local: bool,
}

#[derive(Debug, Subcommand)]
pub enum Setup {
    #[command(
        about = "Add roles and preview typed settings. New roles are inactive. No service, key, download or consent."
    )]
    Plan {
        #[command(flatten)]
        preview: Preview,
        #[arg(
            long,
            required = true,
            value_delimiter = ',',
            help = "One or more roles. Separate with commas."
        )]
        role: Vec<Role>,
        #[arg(
            long = "set",
            value_name = "KEY=VALUE",
            conflicts_with = "input",
            help = "Repeat for each override. Arrays use JSON. Paths are relative to the current directory."
        )]
        changes: Vec<String>,
        #[arg(
            long,
            value_name = "FILE",
            help = "Version 1 JSON snapshot with exactly the selected roles, or - for stdin."
        )]
        input: Option<PathBuf>,
        #[arg(
            long,
            requires = "input",
            help = "Absolute base directory for relative paths on stdin."
        )]
        base_dir: Option<PathBuf>,
    },
    #[command(about = "Save an exact setup plan, leaving intake off.")]
    Apply(Review),
    #[command(about = "Inspect saved roles independently from running services.")]
    Status(Target),
}

#[derive(Debug, Subcommand)]
pub enum Receipt {
    #[command(about = "Check a request after a lost acknowledgement. Do this before retrying.")]
    Status {
        #[command(flatten)]
        target: Target,
        request_id: String,
    },
}

fn invoke(target: &Target, op: Operation) -> Result<Value> {
    if let Some(path) = target.via.as_deref() {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return transport::call(
            path,
            target.owner_uid.ok_or(Fault::Unavailable)?,
            target.grant.as_deref().ok_or(Fault::Unavailable)?,
            &target.profile,
            op,
        );
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = path;
            return Err(Fault::Unavailable);
        }
    }
    if target.owner_uid.is_some() || target.grant.is_some() {
        return Err(Fault::Unavailable);
    }
    let mut store = Store::open(&store::home()?, op.creates_store())?;
    store.owner_clock(&target.profile, &op, || chrono::Utc::now().timestamp())
}

fn render(result: Result<Value>, json: bool) -> ExitCode {
    match result {
        Err(error) => failure(error, json),
        Ok(data) if json => crate::machine::result(json!({"ok":true,"data":data})),
        Ok(data) => {
            let mut out = io::stdout().lock();
            let text = serde_json::to_string_pretty(&data).unwrap();
            match writeln!(out, "{text}") {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            }
        }
    }
}

impl Target {
    fn run(self, op: Operation) -> ExitCode {
        render(invoke(&self, op), self.json)
    }
}

impl Read {
    fn show(self, key: Option<String>, role: Option<Role>) -> ExitCode {
        self.target.run(Operation::Read {
            key,
            role,
            local: self.local,
            effective: self.effective,
        })
    }
}

impl Review {
    fn run(self, make: impl FnOnce(Value) -> Operation) -> ExitCode {
        let result = input::read(&self.plan)
            .and_then(|s| operation::ticket(&s))
            .and_then(|ticket| invoke(&self.target, make(ticket)));
        render(result, self.target.json)
    }
}

fn source(file: &Path, format: Format, base: Option<&Path>) -> Result<settings::Profile> {
    if file == Path::new("-") {
        if base.is_some_and(|b| !b.is_absolute()) {
            return Err(Fault::Input("base_dir"));
        }
        return format::parse(format, &input::read(file)?, base);
    }
    if base.is_some() {
        return Err(Fault::Input("base_dir"));
    }
    let path = std::env::current_dir()?.join(file);
    format::parse(format, &input::read(&path)?, path.parent())
}

impl Preview {
    fn plan(self, build: impl FnOnce() -> Result<Change>) -> ExitCode {
        let result = (|| {
            let change = build()?;
            if self
                .out
                .as_ref()
                .is_some_and(|p| p == Path::new("-") || p.try_exists().unwrap_or(true))
            {
                return Err(Fault::Input("out"));
            }
            let op = Operation::Plan {
                change,
                expected: self.if_revision,
            };
            let value = invoke(&self.target, op)?;
            if let Some(path) = self.out {
                crate::draft::exclusive(&path, store::encode(&value)?.as_bytes())?;
            }
            Ok(value)
        })();
        render(result, self.target.json)
    }
}

impl Setup {
    fn run(self) -> ExitCode {
        match self {
            Self::Status(t) => t.run(Operation::Overview),
            Self::Apply(r) => r.run(|ticket| Operation::Apply {
                ticket,
                setup: true,
            }),
            Self::Plan {
                preview,
                role,
                changes,
                input,
                base_dir,
            } => preview.plan(|| {
                let roles: Roles = role.iter().copied().collect();
                if roles.len() != role.len() {
                    return Err(Fault::Input("role"));
                }
                let settings = if let Some(file) = input {
                    let p = source(&file, Format::Json, base_dir.as_deref())?;
                    if p.roles != roles {
                        return Err(Fault::Input("role"));
                    }
                    p.settings
                } else {
                    settings::assignments(&changes, &std::env::current_dir()?)?
                };
                Ok(Change::Setup { roles, settings })
            }),
        }
    }
}
