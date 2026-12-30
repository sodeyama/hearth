use super::{
    Args, ExitCode, Fault, PathBuf, Result, Role, Store, Subcommand, Value, json, render, store,
};
use chrono::Utc;
use hearth_cli::setup::roots;
use hearth_client::{
    introduction::{self, Application, Choice, Guild, Record, Signed},
    invitation::{Endpoint, Operation, Side, Transcript},
};
use hearth_daemon::{Broker, BrokerError};
use rusqlite::TransactionBehavior;

#[derive(Debug, Args)]
pub struct Options {
    #[arg(
        long,
        help = "Current local controller profile. Stop the controller first."
    )]
    profile: String,
    #[arg(
        long,
        global = true,
        help = "Print a versioned machine-readable result."
    )]
    json: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Args)]
struct Evidence {
    #[arg(
        long,
        help = "Private document received over an authenticated channel."
    )]
    document: PathBuf,
    #[arg(long, help = "Other Guild's independently verified public key.")]
    peer_key: String,
}

#[derive(Debug, Args)]
struct Change {
    #[command(flatten)]
    proof: Evidence,
    #[arg(long, help = "Exact invitation reference from review.")]
    confirm: String,
    #[arg(long, help = "New file to send privately to the other operator.")]
    out: PathBuf,
}

#[derive(Debug, Subcommand)]
enum Action {
    #[command(about = "Display the current Guild key and partner audience for an applicant.")]
    Audience,
    #[command(about = "Verify the signed application and audience before a decision.")]
    MemberReview {
        #[arg(long)]
        application: PathBuf,
    },
    #[command(about = "Record a member decision after independent handle and key verification.")]
    MemberDecide {
        #[arg(long)]
        application: PathBuf,
        #[arg(long)]
        confirm: String,
        #[arg(long, conflicts_with = "decline", required_unless_present = "decline")]
        verified_handle: Option<String>,
        #[arg(long)]
        decline: bool,
        #[arg(long)]
        out: PathBuf,
    },
    #[command(about = "Propose an introduction between two verified HTTPS origins.")]
    Propose {
        #[arg(long)]
        origin: String,
        #[arg(long)]
        peer: String,
        #[arg(long)]
        peer_key: String,
        #[arg(long)]
        peer_origin: String,
        #[arg(long)]
        out: PathBuf,
    },
    #[command(about = "Read the other operator's document without approving it.")]
    Review(Evidence),
    #[command(about = "Approve this exact invitation locally.")]
    Approve(Change),
    #[command(about = "Merge evidence into a saved invitation. Cannot supply local approval.")]
    Exchange(Change),
    #[command(about = "Decline, cancel or withdraw locally and export a signed notice.")]
    End(Change),
    #[command(
        about = "Sign only this operator's 15-minute capacity approval. Does not advertise or permit work."
    )]
    Capacity {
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
    #[command(about = "Inspect or recover a stored introduction.")]
    Show {
        #[arg(long)]
        id: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

impl Options {
    pub fn run(self) -> ExitCode {
        let json = self.json;
        let result = self.perform();
        if let Ok(data) = &result
            && data["exported"] == false
        {
            if json {
                let _ = crate::machine::emit(
                    json!({"ok":false,"error":"output_unavailable","data":data}),
                );
            } else {
                eprintln!("Decision recorded. Recover it to a new output path. {data}");
            }
            return ExitCode::from(3);
        }
        render(result, json)
    }

    fn perform(self) -> Result<Value> {
        let mut store = Store::open(&store::home()?, false)?;
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (revision, profile) = store::load(&tx, &self.profile, None)?;
        if revision == 0 || !profile.roles.contains(&Role::Controller) {
            return Err(Fault::Unavailable);
        }
        roots::isolated(&tx, &store.root, &self.profile, &profile)?;
        let config = profile
            .resolved(&roots::base(&store.root, &self.profile))?
            .guild()?;
        roots::controller_dir(&config.data_dir)?;
        let broker = Broker::open_profile_operator(config).map_err(|_| Fault::Unavailable)?;
        let (current, held) = store::load(&tx, &self.profile, None)?;
        let mut actual = held
            .resolved(&roots::base(&store.root, &self.profile))?
            .guild()?;
        actual.data_dir = actual.data_dir.canonicalize()?;
        if current != revision
            || serde_json::to_vec(&actual).map_err(|_| Fault::InvalidResponse)?
                != serde_json::to_vec(broker.config()).map_err(|_| Fault::InvalidResponse)?
        {
            return Err(Fault::Conflict);
        }
        roots::controller_key(broker.config(), true)?.ok_or(Fault::Unavailable)?;
        let mut data = self.action.run(&broker)?;
        tx.commit()?;
        data["profile_revision"] = revision.into();
        Ok(data)
    }
}

fn fault(err: BrokerError) -> Fault {
    match err {
        BrokerError::Conflict(_) => Fault::Conflict,
        BrokerError::Invalid(_) => Fault::Input("document"),
        _ => Fault::Unavailable,
    }
}

fn read(proof: &Evidence) -> Result<Transcript> {
    introduction::read(&proof.document).map_err(|_| Fault::Input("document"))
}

fn update(broker: &Broker, c: Change, op: Operation) -> Result<(Transcript, Option<PathBuf>)> {
    let doc = read(&c.proof)?;
    let stored = broker
        .record_introduction(&doc, &c.proof.peer_key, &c.confirm, op)
        .map_err(fault)?;
    Ok((stored, Some(c.out)))
}

impl Action {
    fn run(self, broker: &Broker) -> Result<Value> {
        let home = broker.admission_home().map_err(fault)?;
        let review = matches!(self, Self::Review(_));
        let (doc, out) = match self {
            Self::Audience => {
                return Ok(
                    json!({"domain":home.domain,"broker_key":home.key,"partners":broker.audience()}),
                );
            }
            Self::MemberReview { application } => {
                let app: Signed<Application> =
                    introduction::read(&application).map_err(|_| Fault::Input("application"))?;
                let live = broker.review_application(&app).map_err(fault)?;
                return Ok(
                    json!({"application":app.body,"reference":app.body.reference(),"in_window":live,
                    "audience_matches":app.body.audience==broker.audience(),
                    "notice":"Independently verify the handle and key before approval."}),
                );
            }
            Self::MemberDecide {
                application,
                confirm,
                verified_handle,
                decline,
                out,
            } => {
                let app: Signed<Application> =
                    introduction::read(&application).map_err(|_| Fault::Input("application"))?;
                let choice = if decline {
                    Choice::Decline
                } else if verified_handle.as_ref() == Some(&app.body.handle) {
                    Choice::Approve
                } else {
                    return Err(Fault::Input("verified_handle"));
                };
                let decision = broker
                    .decide_application(&app, &confirm, choice)
                    .map_err(fault)?;
                let exported = introduction::create(&out, &decision).is_ok();
                return Ok(
                    json!({"state":"recorded","decision":decision.body,"exported":exported,
                    "recovery":"Repeat member-decide with a new --out path."}),
                );
            }
            Self::Capacity {
                id,
                peer,
                peer_key,
                confirm,
                out,
            } => {
                let partner = Guild {
                    domain: peer,
                    key: peer_key,
                };
                let access = broker
                    .approve_capacity(&id, &partner, &confirm)
                    .map_err(fault)?;
                introduction::create(&out, &access).map_err(|_| Fault::Input("out"))?;
                return Ok(
                    json!({"approval":access.body,"peer":partner,"exposure":false,"work_access":false,
    "notice":"One operator approval only. Both signatures and separate member consent are required."}),
                );
            }
            Self::Propose {
                origin,
                peer,
                peer_key,
                peer_origin,
                out,
            } => {
                let peer = Endpoint {
                    guild: Guild {
                        domain: peer,
                        key: peer_key,
                    },
                    origin: peer_origin,
                };
                (
                    broker.propose_introduction(origin, peer).map_err(fault)?,
                    Some(out),
                )
            }
            Self::Review(proof) => {
                let doc = read(&proof)?;
                broker
                    .review_introduction(&doc, &proof.peer_key)
                    .map_err(fault)?;
                (doc, None)
            }
            Self::Approve(c) => update(broker, c, Operation::Approve)?,
            Self::Exchange(c) => update(broker, c, Operation::Exchange)?,
            Self::End(c) => update(broker, c, Operation::End)?,
            Self::Show { id, out } => (broker.introduction(&id).map_err(fault)?, out),
        };
        let terms = &doc.invitation.body;
        let side = terms.side(&home).ok_or(Fault::InvalidResponse)?;
        let now = Utc::now().timestamp();
        let party = |p: Side| json!({"approved":doc.approval(p).is_some(),"acknowledged":doc.ack(p).is_some(),"ended":doc.ending(p).map(|s|s.body.reason)});
        let exported = out.map(|p| introduction::create(&p, &doc).is_ok());
        Ok(
            json!({"terms":terms,"reference":terms.reference(),"local_side":side,"local":party(side),
          "peer":party(side.other()),"phase":doc.phase(now),"as_of":now,"source":if review{"document"}else{"stored"},
          "work_access":false,"exported":exported,"recovery":"Use show --id with a new --out path."}),
        )
    }
}
