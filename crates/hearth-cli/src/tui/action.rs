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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::draft::TTL;
    use crate::tui::state::{Data, Link};
    use hearth_client::Credentials;
    use hearth_core::SecretKey;

    #[test]
    fn expiry_blocks_a_decision_but_keeps_an_unresolved_attempt_visible() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("job.toml");
        let dir = root.path().join("inbox");
        let connection = Connection {
            profile: None,
            broker: "http://127.0.0.1:7717".into(),
            identity: root.path().join("key"),
        };
        let credentials = Credentials::new(
            "github:alice",
            "guild.tokyo-oss-lab.example",
            SecretKey::from_seed([8; 32]),
        );
        credentials.create(&connection.identity).unwrap();
        Draft::inbox(&dir, &connection.identity).unwrap();
        let manifest = include_str!("../../../../examples/dry-run.hearth.toml")
            .replace("github:sodeyama", "github:alice");
        std::fs::write(&input, manifest).unwrap();
        let now = Utc::now().timestamp();
        let create = |at| {
            let (draft, _) = Draft::prepare(&input, &credentials, &connection.broker, at).unwrap();
            draft.save(&dir).unwrap();
            draft
        };
        let expired = create(now - TTL);
        let pending = create(now);
        let observe = || {
            let mut data = Data::empty(Link::Online);
            crate::tui::review::scan(&mut data, &dir, &connection, &credentials.identity, None);
            data
        };
        let data = observe();
        assert!(data.review(&expired.draft_id).is_none());
        assert!(!data.review(&pending.draft_id).unwrap().checking);
        let reject = |draft: &Draft, seal: &str| {
            apply(
                &dir,
                &connection,
                Decision {
                    submit: false,
                    draft_id: draft.draft_id.clone(),
                    seal: seal.to_owned(),
                },
            )
        };
        assert!(matches!(reject(&expired, &expired.seal), Outcome::Blocked));
        assert!(matches!(reject(&pending, &expired.seal), Outcome::Blocked));
        assert!(matches!(reject(&pending, &pending.seal), Outcome::Rejected));
        assert!(matches!(reject(&pending, &pending.seal), Outcome::Blocked));
        let id = expired.id(&credentials.identity);
        exclusive(
            &dir.join(format!("{}.decision", expired.draft_id)),
            id.as_bytes(),
        )
        .unwrap();
        let recovered = observe();
        assert!(recovered.review(&pending.draft_id).is_none());
        assert!(recovered.review(&expired.draft_id).unwrap().checking);
    }
}
