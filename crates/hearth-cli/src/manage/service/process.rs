use super::{Destination, render};
use chrono::Utc;
use clap::Subcommand;
use hearth_cli::setup::{
    error::{Fault, Result},
    input, lifecycle,
    native::Entry,
    operation,
    registration::Action,
    store::{self, Store},
    supervisor,
    transition::{self, Transition, Work},
};
use serde_json::Value;
use std::{
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant},
};

#[derive(Debug, Subcommand)]
pub enum Lifecycle {
    #[command(
        about = "Prepare a protected lifecycle plan. Requires independent owner approval even for a previously installed service."
    )]
    Plan {
        #[command(flatten)]
        target: Destination,
        #[arg(
            long,
            help = "Install registers this executable. Enable registers the next login. Start launches one local process. Remove preserves all data."
        )]
        action: Action,
        #[arg(long, help = "Require a specific profile revision.")]
        if_revision: Option<u32>,
        #[arg(long, help = "Save the ticket to a new private file.")]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    #[command(
        about = "Apply an approved service plan on its original host. On exit 4 inspect operation status and service status."
    )]
    Apply {
        #[arg(long, help = "Local profile which owns the service.")]
        profile: String,
        #[arg(
            long,
            value_name = "FILE",
            help = "Read the original ticket. Use - for JSON on stdin."
        )]
        plan: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

fn now() -> i64 {
    Utc::now().timestamp()
}

impl Lifecycle {
    pub fn run(self) -> ExitCode {
        match self {
            Self::Plan {
                target,
                action,
                if_revision,
                out,
                json,
            } => render(
                (|| {
                    if out
                        .as_ref()
                        .is_some_and(|p| p.as_os_str() == "-" || p.try_exists().unwrap_or(true))
                    {
                        return Err(Fault::Input("out"));
                    }
                    let mut db = target.open()?;
                    let plan = lifecycle::owner_clock(&mut db, &target.profile, now, |ctx| {
                        lifecycle::plan(ctx, target.role(), action, if_revision)
                    })?;
                    if let Some(path) = out {
                        crate::draft::exclusive(&path, store::encode(&plan)?.as_bytes())?
                    }
                    Ok(plan)
                })(),
                json,
            ),
            Self::Apply {
                profile,
                plan,
                json,
            } => outcome(
                input::read(&plan)
                    .and_then(|s| operation::ticket(&s))
                    .and_then(|t| apply(&profile, &t)),
                json,
            ),
        }
    }
}

fn outcome(result: Result<Value>, json: bool) -> ExitCode {
    let data = match result {
        Ok(data) => data,
        Err(error) => return render(Err(error), json),
    };
    let Some(id) = data["request_id"]
        .as_str()
        .filter(|id| hearth_core::names::is_lower_hex(id, 32))
    else {
        return render(Err(Fault::InvalidResponse), json);
    };
    let status = match data["status"].as_str() {
        Some("confirmed") => return render(Ok(data), json),
        Some(s @ ("pending" | "unconfirmed")) => s,
        _ => return render(Err(Fault::InvalidResponse), json),
    };
    if json {
        let mut error = Fault::Offline.object();
        error["status"] = status.into();
        error["request_id"] = id.into();
        let _ = crate::machine::emit(serde_json::json!({"ok":false,"error":error}));
    } else {
        eprintln!("hearth service {status} / {id}. Check operation status and service status.");
    }
    ExitCode::from(4)
}

fn apply(name: &str, ticket: &Value) -> Result<Value> {
    let mut db = Store::open(&store::home()?, false)?;
    let _guard = match transition::exclusive(&db, name) {
        Ok(guard) => guard,
        Err(Fault::Conflict) => {
            return lifecycle::owner_clock(&mut db, name, now, |ctx| {
                transition::recorded(ctx, ticket)
            });
        }
        Err(err) => return Err(err),
    };
    let mut entry = None;
    let change = lifecycle::owner_clock(&mut db, name, now, |ctx| {
        let change = transition::begin(ctx, ticket, |role, id, revision| {
            let local = Entry::local(ctx.root, name, role, id, revision)?;
            let login = local.login(id, revision);
            entry = Some(local);
            Ok(login)
        })?;
        if matches!(change, Transition::Execute(_)) {
            lifecycle::check_deadline(ticket, ctx.now, now())?;
        }
        Ok(change)
    })?;
    let outcome = match change {
        Transition::Replay(saved) => saved,
        Transition::Execute(work) => {
            let done = execute(&db, name, &work, entry).is_ok();
            lifecycle::owner_clock(&mut db, name, now, |ctx| work.finish(ctx, done))
                .unwrap_or_else(|_| work.pending(name))
        }
    };
    Ok(outcome)
}

fn execute(db: &Store, name: &str, work: &Work, prepared: Option<Entry>) -> Result<()> {
    use Action::*;
    match work.action {
        Install | Remove => Ok(()),
        Enable | Disable => {
            let login = work.login.as_ref().ok_or(Fault::Conflict)?;
            if work.action == Enable {
                prepared.ok_or(Fault::Unavailable)?.enable(login)
            } else {
                Entry::local(&db.root, name, work.role, &login.id, login.revision)?.disable(login)
            }
        }
        Start => launch(db, name, work),
        Stop | Restart => {
            wait_until(|| {
                let report = supervisor::status(&db.conn, name, work.role, now())?;
                Ok(work.ended(&report)? && !supervisor::running(&db.root, name, work.role)?)
            })?;
            if work.action == Restart {
                launch(db, name, work)
            } else {
                Ok(())
            }
        }
    }
}

fn wait_until(mut check: impl FnMut() -> Result<bool>) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        if check()? {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(Fault::Offline)
}

fn launch(db: &Store, name: &str, work: &Work) -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let mut child = Command::new(exe)
        .env_clear()
        .env("HEARTH_HOME", db.root.parent().ok_or(Fault::Unavailable)?)
        .current_dir("/")
        .process_group(0)
        .args([
            "service",
            "run",
            "--role",
            work.role.name(),
            "--profile",
            name,
            "--if-revision",
            &work.revision.to_string(),
            "--activation",
            &work.id,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    wait_until(|| {
        if child.try_wait()?.is_some() {
            return Err(Fault::Unavailable);
        }
        work.progress(&db.conn, name, now())
    })
}
