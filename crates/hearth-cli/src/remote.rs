//! Commands that create an identity or talk to a Guild's broker.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use hearth_client::api::{JobStatus, PublicationClaim};
use hearth_client::auth::sha256_hex;
use hearth_client::{Client, Credentials};
use hearth_core::names::{HANDLE_FORMS, is_handle};
use hearth_core::{EscrowStatus, SecretKey, parse_manifest_toml};
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// How to reach the broker, and as whom.
#[derive(Debug, Args)]
pub struct Connection {
    #[arg(
        long,
        help = "Use this local console profile. Explicit flags and HEARTH_* variables take priority."
    )]
    pub(crate) profile: Option<String>,
    /// URL of the Guild's broker.
    #[arg(
        long,
        env = "HEARTH_BROKER",
        hide_env_values = true,
        default_value = "http://127.0.0.1:7717"
    )]
    pub(crate) broker: String,
    /// Identity file created by `hearth keygen`.
    #[arg(
        long,
        env = "HEARTH_IDENTITY",
        hide_env_values = true,
        default_value = "hearth.key"
    )]
    pub(crate) identity: PathBuf,
}

#[derive(Debug, Subcommand)]
pub enum RemoteCommand {
    /// Create an identity file and print its public key.
    Keygen {
        /// Verifiable handle, such as `github:alice`.
        #[arg(long)]
        handle: String,
        /// Domain of the Guild that will vouch for you.
        #[arg(long)]
        guild: String,
        /// Where to write the identity. Existing files are never overwritten.
        #[arg(long, default_value = "hearth.key")]
        out: PathBuf,
    },
    /// Sign a manifest and submit it to the Guild.
    Submit {
        #[command(flatten)]
        connection: Connection,
        manifest: PathBuf,
    },
    /// Show one job, or list all of them.
    Status {
        #[command(flatten)]
        connection: Connection,
        job_id: Option<String>,
        #[arg(long, help = "Write JSON for your own jobs only.")]
        json: bool,
    },
    /// Show your balance, and whether an operator has to look at your work.
    Balance {
        #[command(flatten)]
        connection: Connection,
        #[arg(long, help = "Write a versioned JSON balance.")]
        json: bool,
    },
    /// Download the artifact of a closed job and check its digest.
    Fetch {
        #[command(flatten)]
        connection: Connection,
        job_id: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Report that a job's artifact has been published.
    Publish {
        #[command(flatten)]
        connection: Connection,
        job_id: String,
        /// Your copy of the file you published, exactly as uploaded.
        #[arg(long)]
        file: PathBuf,
        /// Full hash of a commit on the default branch of the publish target.
        #[arg(long)]
        revision: String,
        /// Where the file is in the repository. Defaults to its name.
        #[arg(long)]
        path: Option<String>,
    },
    /// Stop starting new shards of a job.
    Cancel {
        #[command(flatten)]
        connection: Connection,
        job_id: String,
    },
}

pub fn run(command: RemoteCommand) -> Result<()> {
    if let RemoteCommand::Keygen { handle, guild, out } = command {
        return keygen(&handle, &guild, &out);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(run_remote(command))
}

fn keygen(handle: &str, guild: &str, out: &Path) -> Result<()> {
    if !is_handle(handle) {
        return Err(format!("the handle must be {HANDLE_FORMS}").into());
    }
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|err| err.to_string())?;
    let credentials = Credentials::new(handle, guild, SecretKey::from_seed(seed));
    credentials.create(out)?;
    eprintln!(
        "Wrote {}. Back it up: a lost key cannot be recovered.",
        out.display()
    );
    eprintln!("Ask your Guild operator to register this public key:");
    print(&format!("{}\n", credentials.identity.public_key))
}

async fn run_remote(command: RemoteCommand) -> Result<()> {
    match command {
        RemoteCommand::Keygen { .. } => unreachable!("handled without a connection"),
        RemoteCommand::Submit {
            connection,
            manifest,
        } => {
            let text = fs::read_to_string(manifest)?;
            // Report mistakes without a round trip.
            parse_manifest_toml(&text)?;
            print_job(&connection.open()?.submit_job(text).await?)
        }
        RemoteCommand::Status {
            connection, job_id, ..
        } => {
            let client = connection.open()?;
            match job_id {
                Some(job_id) => print_job(&client.job(&job_id).await?),
                None => print(&client.jobs().await?.iter().map(summary).collect::<String>()),
            }
        }
        RemoteCommand::Balance { connection, .. } => {
            let member = connection.open()?.member_status().await?;
            let mut text = format!("{}\n", member.member_id);
            text += &format!("  balance     {:.2} NCU\n", member.balance_ncu);
            text += &format!("  reserved    {:.2} NCU\n", member.reserved_ncu);
            text += &format!("  open cases  {}\n", member.open_cases);
            if member.suspended {
                text += "  suspended from submitting jobs\n";
            }
            print(&text)
        }
        RemoteCommand::Fetch {
            connection,
            job_id,
            out,
        } => fetch(&connection.open()?, &job_id, &out).await,
        RemoteCommand::Publish {
            connection,
            job_id,
            file,
            revision,
            path,
        } => {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let claim = PublicationClaim {
                revision,
                path: path.unwrap_or_else(|| name.into_owned()),
                sha256: sha256_hex(&fs::read(file)?),
            };
            let job = connection
                .open()?
                .claim_publication(&job_id, &claim)
                .await?;
            print_job(&job)
        }
        RemoteCommand::Cancel { connection, job_id } => {
            print_job(&connection.open()?.cancel_job(&job_id).await?)
        }
    }
}

impl Connection {
    pub(crate) fn still_current(&self, client: &Client) -> bool {
        Credentials::load(&self.identity)
            .is_ok_and(|current| current.identity == client.credentials().identity)
    }

    pub(crate) fn open(&self) -> Result<Client> {
        let credentials = Credentials::load(&self.identity)?;
        Ok(Client::new(&self.broker, credentials)?)
    }
}

/// Download to a temporary name, so that `out` only ever holds a complete
/// artifact with the right digest.
async fn fetch(client: &Client, job_id: &str, out: &Path) -> Result<()> {
    let Some(expected) = client.job(job_id).await?.artifact_sha256 else {
        return Err("the job has no artifact yet".into());
    };
    if out.exists() {
        return Err(format!("{} already exists", out.display()).into());
    }
    let mut partial = out.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);

    let mut response = client.artifact(job_id).await?;
    let mut hasher = Sha256::new();
    let mut file = io::BufWriter::new(File::create(&partial)?);
    while let Some(chunk) = response.chunk().await? {
        hasher.update(&chunk);
        file.write_all(&chunk)?;
    }
    file.into_inner()?.sync_all()?;
    let actual = hex::encode(hasher.finalize());
    if actual != expected {
        fs::remove_file(&partial)?;
        return Err(format!("downloaded {actual}, but the job produced {expected}").into());
    }
    fs::rename(&partial, out)?;
    print(&format!("{expected}  {}\n", out.display()))
}

/// Write to stdout. A reader that has seen enough, such as `head`, is not an
/// error.
pub(crate) fn print(text: &str) -> Result<()> {
    match io::stdout().write_all(text.as_bytes()) {
        Err(err) if err.kind() != io::ErrorKind::BrokenPipe => Err(err.into()),
        _ => Ok(()),
    }
}

fn summary(job: &JobStatus) -> String {
    format!(
        "{}  {}/{} verified  {}  {}\n",
        job.job_id,
        job.shards.verified,
        job.shards.total,
        state(job),
        job.name
    )
}

fn print_job(job: &JobStatus) -> Result<()> {
    let (shards, escrow) = (&job.shards, &job.escrow);
    let mut text = format!("{}  {}\n", job.job_id, job.name);
    text += &format!("  state     {}\n", state(job));
    text += &format!(
        "  shards    {} open, {} verified ({} audited), {} failed\n",
        shards.open, shards.verified, shards.audited, shards.failed
    );
    if shards.doubtful > 0 {
        text += &format!(
            "  doubtful  {} not audited, from workers who were wrong about something else\n",
            shards.doubtful
        );
    }
    if job.given_up > 0 {
        text += &format!("  given up  {} times by workers\n", job.given_up);
    }
    if let Some(sha256) = &job.artifact_sha256 {
        text += &format!("  artifact  {sha256}\n");
    }
    text += &format!(
        "  escrow    {:?}, {:.2} NCU\n",
        escrow.status, escrow.locked_ncu
    );
    if let Some(deadline) = escrow.deadline {
        text += &format!(
            "  publish   to {} by {}\n",
            escrow.publish_target,
            deadline.format("%F %R UTC")
        );
    }
    if let Some(claim) = &escrow.claim {
        text += &format!("  reported  {} at {}\n", claim.path, claim.revision);
        match &escrow.problem {
            Some(problem) => text += &format!("  check     not confirmed: {problem}\n"),
            None if escrow.status == EscrowStatus::Locked => text += "  check     pending\n",
            None => {}
        }
    }
    print(&text)
}

pub(crate) fn state(job: &JobStatus) -> &'static str {
    match (job.closed_at, job.cancelled) {
        (Some(_), _) => "closed",
        (None, true) => "cancelling",
        (None, false) => "open",
    }
}
