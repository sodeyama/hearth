#[cfg(any(target_os = "macos", target_os = "linux"))]
mod process;
use super::{failure, render};
use chrono::Utc;
use clap::{Args, Subcommand};
use hearth_cli::setup::registration::Activation;
use hearth_cli::setup::{
    error::{Fault, Result},
    schema::Role,
    store,
    supervisor::{self, Lease},
};
use hearth_daemon::{Broker, serve};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

#[derive(Debug, Args)]
pub struct Destination {
    #[arg(long, help = "Local profile name.")]
    profile: String,
    #[arg(long,value_parser=["controller","worker"],help="One background role. The console is an independent client.")]
    role: String,
}

impl Destination {
    fn role(&self) -> Role {
        if self.role == "controller" {
            Role::Controller
        } else {
            Role::Worker
        }
    }
    fn open(&self) -> Result<store::Store> {
        store::Store::open(&store::home()?, false)
    }
}

#[derive(Debug, Subcommand)]
pub enum Service {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[command(flatten)]
    Lifecycle(process::Lifecycle),
    #[command(
        about = "Run in the foreground until stopped. Controllers serve queued work. Worker supervision starts with intake off."
    )]
    Run {
        #[command(flatten)]
        target: Destination,
        #[arg(long, help = "Reject a changed profile before startup.")]
        if_revision: Option<u32>,
        #[arg(
            long,
            requires = "if_revision",
            conflicts_with = "login_entry",
            help = "One-time child of a reviewed service action. Requires the local pending request."
        )]
        activation: Option<String>,
        #[arg(
            long,
            requires = "if_revision",
            help = "Installed user login entry. Requires current local approval."
        )]
        login_entry: Option<String>,
    },
    #[command(
        about = "Inspect one local supervisor. Missing and stale observations are unconfirmed."
    )]
    Status {
        #[command(flatten)]
        target: Destination,
        #[arg(long)]
        json: bool,
    },
    #[command(
        about = "Request graceful shutdown of one exact local supervisor. Check status until the service confirms exit."
    )]
    Stop {
        #[command(flatten)]
        target: Destination,
        #[arg(
            long,
            help = "Current instance from service status. Never use a process ID."
        )]
        instance: String,
        #[arg(long)]
        json: bool,
    },
}

impl Service {
    pub fn run(self) -> ExitCode {
        match self {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Self::Lifecycle(change) => change.run(),
            Self::Run {
                target,
                if_revision,
                activation,
                login_entry,
            } => match foreground(
                &target,
                if_revision,
                activation
                    .as_deref()
                    .map(Activation::Request)
                    .or_else(|| login_entry.as_deref().map(Activation::Login)),
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => failure(e, false),
            },
            Self::Status { target, json } => render(
                target.open().and_then(|db| {
                    supervisor::status(
                        &db.conn,
                        &target.profile,
                        target.role(),
                        Utc::now().timestamp(),
                    )
                }),
                json,
            ),
            Self::Stop {
                target,
                instance,
                json,
            } => render(
                target.open().and_then(|mut db| {
                    supervisor::manual_stop(
                        &mut db,
                        &target.profile,
                        target.role(),
                        &instance,
                        Utc::now().timestamp(),
                    )
                }),
                json,
            ),
        }
    }
}

pub(super) fn state_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.is_dir()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
        {
            return Err(Fault::Unavailable);
        }
    }
    Ok(())
}

type Instance = Arc<Mutex<Lease>>;

fn foreground(
    dest: &Destination,
    expected: Option<u32>,
    trigger: Option<Activation<'_>>,
) -> Result<()> {
    let role = dest.role();
    let lease = Lease::activated(
        dest.open()?,
        &dest.profile,
        role,
        expected,
        || Utc::now().timestamp(),
        trigger,
    )?;
    let profile = lease.profile.clone();
    let shared = Arc::new(Mutex::new(lease));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        match role {
            Role::Controller => {
                let cfg = profile.guild()?;
                state_dir(&cfg.data_dir)?;
                let listener = tokio::net::TcpListener::bind(cfg.listen).await?;
                let broker = Broker::open(cfg).map_err(|_| Fault::Unavailable)?;
                let broker = if profile.get("controller.device_control") == true {
                    broker
                        .with_device_control()
                        .map_err(|_| Fault::Unavailable)?
                } else {
                    broker
                };
                let (send, recv) = std::sync::mpsc::channel();
                let lease = shared.clone();
                let shutdown = async move {
                    let _ = send.send(monitor(lease).await);
                };
                serve(Arc::new(broker), listener, shutdown)
                    .await
                    .map_err(|e| {
                        if e.kind() == std::io::ErrorKind::AddrInUse {
                            Fault::Conflict
                        } else {
                            Fault::Unavailable
                        }
                    })?;
                recv.try_recv().map_err(|_| Fault::Unavailable)??;
            }
            Role::Worker => {
                eprintln!("hearth: worker supervisor running, intake off");
                worker(&dest.profile, shared.clone()).await?;
            }
            Role::Console => return Err(Fault::Input("role")),
        }
        Ok(())
    });
    shared
        .lock()
        .map_err(|_| Fault::Unavailable)?
        .finish(result.is_ok(), Utc::now().timestamp())?;
    result
}

async fn worker(name: &str, shared: Instance) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use hearth_cli::setup::sharing::Slot;
        let mut slot = Slot::open(name, shared.lock().map_err(|_| Fault::Unavailable)?.id())?;
        async fn drive(slot: &mut Slot) -> Result<()> {
            loop {
                slot.poll(Utc::now().timestamp())?;
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
        }
        let result = tokio::select! {
            biased;
            outcome=monitor(shared)=>outcome,
            r=drive(&mut slot)=>r,
            _=report_while_active(name)=>Ok(()),
        };
        slot.shutdown(Utc::now().timestamp())?;
        result
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        tokio::select! {outcome=monitor(shared)=>outcome,_=report_while_active(name)=>Ok(())}
    }
}

async fn report_while_active(name: &str) {
    use hearth_cli::setup::reporting;
    use hearth_client::device::REPORT_INTERVAL;
    loop {
        if let Ok(root) = store::home()
            && let Ok(mut s) = store::Store::open(&root, false)
            && let Ok(saved) = reporting::sync(&mut s, name, true).await
            && saved.pending_ack()
        {
            let _ = reporting::sync(&mut s, name, true).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(REPORT_INTERVAL)).await;
    }
}

async fn monitor(shared: Instance) -> Result<()> {
    let signal = shutdown();
    tokio::pin!(signal);
    let mut retries = 0;
    loop {
        let current = shared.clone();
        let beat = tokio::task::spawn_blocking(move || {
            current
                .lock()
                .map_err(|_| Fault::Unavailable)?
                .heartbeat(Utc::now().timestamp())
        })
        .await
        .map_err(|_| Fault::Unavailable)?;
        match beat {
            Ok(true) => return Ok(()),
            Ok(false) => retries = 0,
            Err(Fault::Conflict) if retries < 2 => retries += 1,
            Err(e) => return Err(e),
        }
        let wait = if retries == 0 { 1000 } else { 100 };
        tokio::select! {
            _=&mut signal=>return Ok(()),
            _=tokio::time::sleep(std::time::Duration::from_millis(wait))=>()
        }
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {_=tokio::signal::ctrl_c()=>(),_=term.recv()=>()}
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
