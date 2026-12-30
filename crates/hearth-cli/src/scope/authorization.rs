use super::*;
use hearth_client::{
    document::Signed,
    scoped::{Close, Fetch, Stage, Submission},
};

#[derive(Debug, Args)]
pub(super) struct Authorization {
    #[arg(help = "The exact approved v1alpha2 manifest.")]
    manifest: PathBuf,
    #[arg(long, help = "Separate signed file created by scope sign.")]
    approval: PathBuf,
    #[arg(long, help = "Independently verified home operator key.")]
    broker_key: String,
    #[arg(
        long,
        help = "Credential of the requester. Signing authorizes this action if the file is delivered."
    )]
    identity: PathBuf,
    #[arg(
        long,
        help = "Full review reference for stage or retrieval. Use the exact stage reference to close."
    )]
    confirm: String,
    #[arg(
        long,
        help = "New private output file. Never overwrite a previous intention."
    )]
    out: PathBuf,
}

#[derive(Debug, Args)]
pub(super) struct Withdrawal {
    #[command(flatten)]
    author: Authorization,
    #[arg(
        long,
        help = "Exact stage statement to withdraw, even if its submission window has passed."
    )]
    stage: PathBuf,
}

impl Withdrawal {
    pub(super) fn run(self) -> Result<Value, Failure> {
        self.author.prepare(Operation::Close(&self.stage))
    }
}

pub(super) enum Operation<'a> {
    Stage,
    Close(&'a Path),
    Fetch,
}

impl Authorization {
    pub(super) fn prepare(self, action: Operation<'_>) -> Result<Value, Failure> {
        let manifest = read(&self.manifest)?;
        let approval: ScopeApproval = document::read(&self.approval).map_err(|_| Failure::Input)?;
        let owner = Credentials::load(&self.identity).map_err(|_| Failure::Unavailable)?;
        let who = Account {
            guild: Guild {
                domain: owner.identity.guild_domain.clone(),
                key: self.broker_key,
            },
            member: owner.identity.canonical_id(),
            key: owner.key.public_key(),
        };
        if owner.identity.public_key != who.key {
            return Err(Failure::Input);
        }
        let job = approval.verify(&manifest, &who).ok_or(Failure::Input)?;
        let review = job.draft().review.reference();
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| Failure::Unavailable)?;
        let request = hex::encode(nonce);
        let issued = chrono::Utc::now().timestamp_millis();
        let (state, reference) = match action {
            Operation::Close(path) => {
                let stage: Signed<Stage> = document::read(path).map_err(|_| Failure::Input)?;
                let first = stage.body.issued;
                if stage.body.reference() != self.confirm {
                    return Err(Failure::Input);
                }
                let file = Submission {
                    manifest,
                    approval,
                    stage,
                };
                let close = Close {
                    job: job.id().into(),
                    stage: self.confirm,
                    request,
                    issued,
                }
                .sign(&owner.key)
                .map_err(|_| Failure::Input)?;
                if !close.closes(&file, &who, first, issued) {
                    return Err(Failure::Input);
                }
                document::create(&self.out, &close).map_err(|_| Failure::Unavailable)?;
                ("close_prepared", close.body.reference())
            }
            Operation::Fetch => {
                if review != self.confirm {
                    return Err(Failure::Input);
                }
                let fetch = Fetch {
                    requester: who.clone(),
                    review: review.clone(),
                    request,
                    issued,
                }
                .sign(&owner.key)
                .map_err(|_| Failure::Input)?;
                if !fetch.requested(&who, &job, issued) {
                    return Err(Failure::Input);
                }
                document::create(&self.out, &fetch).map_err(|_| Failure::Unavailable)?;
                ("fetch_prepared", fetch.body.reference())
            }
            Operation::Stage => {
                if review != self.confirm {
                    return Err(Failure::Input);
                }
                let stage = Stage {
                    review: review.clone(),
                    request,
                    issued,
                }
                .sign(&owner.key)
                .map_err(|_| Failure::Input)?;
                let file = Submission {
                    manifest,
                    approval,
                    stage,
                };
                file.verify(&who, issued).ok_or(Failure::Input)?;
                document::create(&self.out, &file.stage).map_err(|_| Failure::Unavailable)?;
                ("stage_prepared", file.stage.body.reference())
            }
        };
        Ok(
            json!({"ok":true,"state":state,"reference":reference,"review":review,"job":job.id(),
            "issued_ms":issued,"expires_ms":issued+60_000,"submitted":false,"reserved":false,
            "live_eligibility_checked":false,"applied":false,
            "next":"Offline authorization only. No broker was contacted. This file does not prove acceptance, withdrawal or delivery."}),
        )
    }
}
