use super::{Args, GuildArgs, PathBuf, Subcommand};

#[derive(Debug, Args)]
pub struct Invite {
    #[command(subcommand)]
    pub action: Action,
    #[arg(
        long,
        global = true,
        help = "Print the terms and local status as one JSON object."
    )]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct Input {
    #[command(flatten)]
    pub guild: GuildArgs,
    #[arg(
        long,
        help = "A private introduction document received by a trusted channel."
    )]
    pub document: PathBuf,
    #[arg(long, help = "Expected broker public key, verified independently.")]
    pub peer_key: String,
}

#[derive(Debug, Args)]
pub struct Change {
    #[command(flatten)]
    pub input: Input,
    #[arg(long, help = "Exact invitation reference inspected with review.")]
    pub confirm: String,
    #[arg(long, help = "Create a new file with the stored signed response.")]
    pub out: PathBuf,
}

#[derive(Debug, Subcommand)]
pub enum Action {
    #[command(
        about = "Sign a one-day invitation, without approving or enabling work. Offline operator only."
    )]
    Propose {
        #[command(flatten)]
        guild: GuildArgs,
        #[arg(long, help = "Our canonical HTTPS origin ending in /.")]
        origin: String,
        #[arg(long, help = "Domain of the intended Guild.")]
        peer: String,
        #[arg(
            long,
            help = "Independently verified broker public key of the intended Guild."
        )]
        peer_key: String,
        #[arg(
            long,
            help = "Expected canonical HTTPS origin of that broker ending in /."
        )]
        peer_origin: String,
        #[arg(long, help = "Create a new invitation document for private delivery.")]
        out: PathBuf,
    },
    #[command(
        about = "Verify the received evidence without accepting it. No contact with either endpoint."
    )]
    Review(Input),
    #[command(
        about = "Approve these exact terms locally and confirm saved bilateral approvals. Offline only."
    )]
    Approve(Change),
    #[command(
        about = "Import a response for a saved proposal. Never grants local approval. Offline only."
    )]
    Exchange(Change),
    #[command(
        about = "Decline, cancel or withdraw locally before returning a signed notice. Offline only."
    )]
    End(Change),
    #[command(
        about = "Sign only this operator's 15-minute capacity approval. Does not advertise or permit work."
    )]
    Capacity {
        #[command(flatten)]
        guild: GuildArgs,
        #[arg(long, help = "ID of an active introduction.")]
        id: String,
        #[arg(long, help = "Verified partner domain.")]
        peer: String,
        #[arg(long, help = "Independently verified partner broker key.")]
        peer_key: String,
        #[arg(long, help = "Exact invitation reference from show.")]
        confirm: String,
        #[arg(long, help = "New private file for this approval only.")]
        out: PathBuf,
    },
    #[command(about = "Inspect a stored invitation and optionally recover the document.")]
    Show {
        #[command(flatten)]
        guild: GuildArgs,
        #[arg(long)]
        id: String,
        #[arg(
            long,
            help = "Create a new copy of the stored evidence for private delivery."
        )]
        out: Option<PathBuf>,
    },
}
