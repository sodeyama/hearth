use std::fs::File;
use std::path::Path;

use chrono::Utc;
use hearth_core::names::is_lower_hex;

use crate::draft::{Draft, exclusive, private};
use crate::machine::{Failure, bounded};
use crate::remote::Connection;

#[derive(Clone)]
pub struct Decision {
    pub draft_id: String,
    pub seal: String,
    pub submit: bool,
}

pub enum Outcome {
    Rejected,
    Submitted(String),
    Unknown(String),
    Blocked,
}

pub fn apply(dir: &Path, connection: &Connection, action: Decision) -> Outcome {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Outcome::Blocked;
    };
    rt.block_on(decide(dir, connection, action))
        .unwrap_or(Outcome::Blocked)
}

async fn decide(dir: &Path, connection: &Connection, action: Decision) -> Result<Outcome, Failure> {
    let no = Failure::Unavailable;
    if !private(dir, &connection.identity) || !is_lower_hex(&action.draft_id, 32) {
        return Err(no);
    }
    let client = connection.open().map_err(|_| no)?;
    let who = &client.credentials().identity;
    let path = dir.join(format!("{}.json", action.draft_id));
    if action.submit {
        let member = bounded(client.own_balance()).await?;
        if member.suspended {
            return Err(no);
        }
    }
    let fresh = connection.open().map_err(|_| no)?;
    if fresh.credentials().identity != *who {
        return Err(no);
    }
    let record = Draft::open(&path, &connection.broker, who)?;
    record.terms(who)?;
    if action.seal != record.seal || record.expires_at <= Utc::now().timestamp() {
        return Err(no);
    }
    let id = record.id(who);
    let choice = dir.join(format!("{}.decision", record.draft_id));
    let mark = if action.submit {
        id.as_bytes()
    } else {
        b"rejected"
    };
    exclusive(&choice, mark).map_err(|_| no)?;
    File::open(dir).and_then(|f| f.sync_all()).map_err(|_| no)?;
    if !action.submit {
        return Ok(Outcome::Rejected);
    }
    if record.expires_at <= Utc::now().timestamp() {
        return Ok(Outcome::Unknown(id));
    }
    Ok(match bounded(fresh.submit_owned(record.manifest)).await {
        Ok(_) => Outcome::Submitted(id),
        Err(_) => Outcome::Unknown(id),
    })
}
