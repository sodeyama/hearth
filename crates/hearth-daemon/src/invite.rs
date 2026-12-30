use super::{Error, Utc};
use hearth_client::{
    introduction::{self, Guild, Record},
    invitation::{Endpoint, Operation, Side, Transcript},
};
use hearth_daemon::Broker;
use hearth_daemon::commands::invite::{Action, Change, Invite};
use serde_json::json;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn update(change: Change, operation: Operation) -> Result<(Transcript, Side, Option<PathBuf>)> {
    let input = change.input;
    let broker = Broker::open_operator(&input.guild.config)?;
    let doc: Transcript = introduction::read(&input.document)?;
    let stored = broker.record_introduction(&doc, &input.peer_key, &change.confirm, operation)?;
    let side = side(&broker, &stored)?;
    Ok((stored, side, Some(change.out)))
}

fn side(broker: &hearth_daemon::Broker, doc: &Transcript) -> Result<Side> {
    let cfg = broker.config();
    let home = Guild {
        domain: cfg.domain.clone(),
        key: hearth_daemon::broker_key(&cfg.data_dir)?.public_key(),
    };
    doc.invitation
        .body
        .side(&home)
        .ok_or("invitation is for a different Guild".into())
}

fn export(doc: &Transcript, path: &Path) -> Result<()> {
    if introduction::create(path, doc).is_err() {
        return Err(format!("saved invitation {}, but could not create its file. Use invite show --id with a new --out path",doc.invitation.body.id).into());
    }
    Ok(())
}

pub fn run(invite: Invite) -> Result<()> {
    let review = matches!(&invite.action, Action::Review(_));
    let (doc, side, out) = match invite.action {
        Action::Propose {
            guild,
            origin,
            peer,
            peer_key,
            peer_origin,
            out,
        } => {
            let broker = Broker::open_operator(&guild.config)?;
            let endpoint = Endpoint {
                guild: Guild {
                    domain: peer,
                    key: peer_key,
                },
                origin: peer_origin,
            };
            (
                broker.propose_introduction(origin, endpoint)?,
                Side::Initiator,
                Some(out),
            )
        }
        Action::Capacity {
            guild,
            id,
            peer,
            peer_key,
            confirm,
            out,
        } => {
            let broker = Broker::open_operator(&guild.config)?;
            let partner = Guild {
                domain: peer,
                key: peer_key,
            };
            let access = broker.approve_capacity(&id, &partner, &confirm)?;
            introduction::create(&out, &access)?;
            if invite.json {
                let mut report = json!({"approval":access.body,"peer":partner,"exposure":false,"work_access":false,
    "notice":"One operator approval only. Both signatures and separate member consent are required."});
                report["version"] = 1.into();
                report["source"] = "stored".into();
                println!("{report}");
            } else {
                println!(
                    "One capacity approval for {} {} until {} UTC seconds. No listings or work enabled.",
                    partner.domain, partner.key, access.body.expires
                );
            }
            return Ok(());
        }
        Action::Show { guild, id, out } => {
            let broker = Broker::open_operator(&guild.config)?;
            let stored = broker.introduction(&id)?;
            let side = side(&broker, &stored)?;
            (stored, side, out)
        }
        Action::Review(input) => {
            let broker = Broker::open_operator(&input.guild.config)?;
            let doc: Transcript = introduction::read(&input.document)?;
            let side = broker.review_introduction(&doc, &input.peer_key)?;
            (doc, side, None)
        }
        Action::Approve(change) => update(change, Operation::Approve)?,
        Action::Exchange(change) => update(change, Operation::Exchange)?,
        Action::End(change) => update(change, Operation::End)?,
    };
    if let Some(path) = out {
        export(&doc, &path)?;
    }
    let now = Utc::now().timestamp();
    let terms = &doc.invitation.body;
    let source = if review { "document" } else { "stored" };
    let party = |s| {
        json!({
            "approved":doc.approval(s).is_some(),"acknowledged":doc.ack(s).is_some(),
            "ended":doc.ending(s).map(|x|x.body.reason)
        })
    };
    let notice = if review {
        "Evidence in this file only. Check both domains, keys and origins before approval. No local decision was made."
    } else {
        "Local record only. Exchange the saved file privately. Remote readiness is unknown."
    };
    let report = json!({"version":1,"source":source,"as_of":now,"phase":doc.phase(now),
        "terms":terms,"reference":terms.reference(),"local_side":side,
        "local":party(side),"peer":party(side.other()),"work_access":false,"notice":notice});
    if invite.json {
        println!("{report}");
    } else {
        println!("Invitation {}   {:?} ({source})", terms.id, doc.phase(now));
        for (label, role) in [("Local", side), ("Peer", side.other())] {
            let ep = terms.endpoint(role);
            println!(
                "{label}  {}  {}  {}",
                ep.guild.domain, ep.origin, ep.guild.key
            );
            println!("  {:?}  {}", role, party(role));
        }
        println!(
            "{}   Unix seconds {} to {} (exclusive)",
            terms.protocol, terms.issued, terms.expires
        );
        println!("Reference: {}", terms.reference());
        println!("{notice} No job, device or credit access.");
    }
    Ok(())
}
