use super::{
    enrollment::{self, Enrollment},
    error::{Fault, Result},
    store::{self, Store},
};
use hearth_client::{ClientError, control::Reporter, device::ReportReply};
use rusqlite::{TransactionBehavior, params};

struct Attempt {
    reporter: Reporter,
    sequence: u32,
    nonce: String,
    observed: u32,
}

fn begin(s: &mut Store, name: &str, periodic: bool) -> Result<Attempt> {
    let tx = s
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let e = enrollment::latest(&tx, name)?.ok_or(Fault::Unavailable)?;
    if e.state == "revoked" || periodic && e.state != "confirmed" {
        return Err(Fault::Unavailable);
    }
    if enrollment::configured(&tx, &s.root, name)? != e.url {
        return Err(Fault::Conflict);
    }
    let key = enrollment::key(&s.root, &e.pairing)?;
    let reporter = Reporter::new(&e.url, &e.pairing, key).map_err(|_| Fault::InvalidResponse)?;
    let nonce = e.pairing.request_id;
    let sequence = e.sequence.checked_add(1).ok_or(Fault::Conflict)?;
    if tx.execute(
        "UPDATE enrollments SET sequence=?1 WHERE name=?2 AND nonce=?3 AND sequence=?4",
        params![sequence, name, nonce, e.sequence],
    )? != 1
    {
        return Err(Fault::Conflict);
    }
    tx.commit()?;
    Ok(Attempt {
        reporter,
        sequence,
        nonce,
        observed: e.closed,
    })
}

fn save(
    s: &mut Store,
    name: &str,
    attempt: &Attempt,
    reply: &ReportReply,
    at: i64,
) -> Result<Enrollment> {
    let tx = s
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let e = enrollment::latest(&tx, name)?.ok_or(Fault::Unavailable)?;
    if e.state == "revoked"
        || e.pairing.request_id != attempt.nonce
        || attempt.sequence != e.sequence
        || attempt.observed != e.closed
        || enrollment::configured(&tx, &s.root, name)? != e.url
    {
        return Err(Fault::Conflict);
    }
    if reply.version != 1
        || reply.sequence != attempt.sequence
        || reply.target != e.pairing.target
        || reply.fingerprint != e.pairing.fingerprint()
        || reply.stop_revision < e.closed
    {
        return Err(Fault::InvalidResponse);
    }
    let state = if reply.revoked {
        "revoked"
    } else {
        "confirmed"
    };
    let ack = if reply.revoked {
        e.confirmed
    } else {
        attempt.observed
    };
    if tx.execute("UPDATE enrollments SET state=?1,closed=?2,confirmed=?3,last_reply=?4 WHERE name=?5 AND nonce=?6",
        params![state,reply.stop_revision,ack,at,name,attempt.nonce])?!=1{return Err(Fault::Conflict)}
    if reply.stop_revision > e.closed || reply.revoked {
        super::sharing::remote(&tx, name, at)?
    }
    if e.state != state {
        enrollment::binding_changed(&tx, name, at)?
    }
    if e.state != state || reply.stop_revision != e.closed || ack != e.confirmed {
        store::record(&tx, name, "device", at, state, &attempt.nonce)?;
    }
    let saved = enrollment::latest(&tx, name)?.ok_or(Fault::Unavailable)?;
    tx.commit()?;
    Ok(saved)
}

pub async fn sync(s: &mut Store, name: &str, periodic: bool) -> Result<Enrollment> {
    let attempt = begin(s, name, periodic)?;
    let reply = attempt
        .reporter
        .report(attempt.sequence, attempt.observed)
        .await
        .map_err(|e| match e {
            ClientError::Refused { .. } => Fault::Unavailable,
            ClientError::InvalidAnswer(_) => Fault::InvalidResponse,
            _ => Fault::Offline,
        })?;
    save(s, name, &attempt, &reply, chrono::Utc::now().timestamp())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::setup::{schema::Role, settings::Profile};
    use enrollment::{Intent, prepare};
    use hearth_client::device::{Pairing, Target};
    use hearth_core::SecretKey;

    fn setup() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("state"), true).unwrap();
        let mut p = Profile::default();
        p.roles.insert(Role::Worker);
        s.conn
            .execute(
                "INSERT INTO revisions VALUES('lab',1,?1)",
                [store::encode(&p).unwrap()],
            )
            .unwrap();
        (dir, s)
    }
    fn pair(
        s: &mut Store,
        now: i64,
        renew: Option<&str>,
        replacement: Option<Target>,
    ) -> Result<Pairing> {
        let pin = SecretKey::from_seed([40; 32]).public_key();
        prepare(
            s,
            "lab",
            Intent {
                owner: "github:alice@home.example",
                broker_key: &pin,
                replacement,
                renew,
            },
            now,
        )
    }
    fn answer(p: &Pairing, n: u32, stop_revision: u32) -> ReportReply {
        ReportReply {
            version: 1,
            target: p.target.clone(),
            sequence: n,
            fingerprint: p.fingerprint(),
            revoked: false,
            stop_revision,
            challenge: None,
        }
    }

    #[tokio::test]
    async fn do_not_confirm_a_stop_before_saving_it_or_an_old_reply_after_a_lost_request() {
        let (_dir, mut s) = setup();
        let p = pair(&mut s, 10, None, None).unwrap();
        assert_eq!(pair(&mut s, 100, None, None).unwrap(), p);
        assert!(begin(&mut s, "lab", true).is_err());
        let first = begin(&mut s, "lab", false).unwrap();
        let second = begin(&mut s, "lab", false).unwrap();
        assert!(save(&mut s, "lab", &first, &answer(&p, 1, 0), 11).is_err());
        let mut reply = answer(&p, 2, 5);
        reply.fingerprint = "x".into();
        assert!(save(&mut s, "lab", &second, &reply, 12).is_err());
        let saved = save(&mut s, "lab", &second, &answer(&p, 2, 5), 12).unwrap();
        assert_eq!(saved.summary()["acknowledged"], 0);
        assert_eq!(saved.summary_at(11)["recent_reply"], false);
        assert_eq!(saved.summary_at(12)["recent_reply"], true);
        assert_eq!(saved.summary_at(56)["recent_reply"], true);
        assert_eq!(saved.summary_at(57)["recent_reply"], false);
        let mut s = Store::open(&s.root, false).unwrap();
        let next = begin(&mut s, "lab", true).unwrap();
        assert_eq!((next.sequence, next.observed), (3, 5));
        assert!(save(&mut s, "lab", &next, &answer(&p, 3, 4), 13).is_err());
        let ok = save(&mut s, "lab", &next, &answer(&p, 3, 5), 13).unwrap();
        assert_eq!(ok.summary()["acknowledged"], 5);
        let revoke = begin(&mut s, "lab", true).unwrap();
        let mut reply = answer(&p, 4, 6);
        reply.revoked = true;
        let stopped = save(&mut s, "lab", &revoke, &reply, 14).unwrap();
        assert_eq!(stopped.state, "revoked");
        assert_eq!(stopped.summary()["acknowledged"], 5);
        assert!(begin(&mut s, "lab", false).is_err());
        assert!(pair(&mut s, 20, None, None).is_err());
        let mut replace = p.target.clone();
        replace.generation += 1;
        let new = pair(&mut s, 20, None, Some(replace)).unwrap();
        assert_ne!(p.device_key, new.device_key);
        assert_eq!(begin(&mut s, "lab", false).unwrap().observed, 0);
    }

    #[test]
    fn renew_only_the_fingerprinted_expired_request_and_refuse_readable_device_secrets() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, mut s) = setup();
        let p = pair(&mut s, 10, None, None).unwrap();
        let hash = p.fingerprint();
        assert!(pair(&mut s, 50, Some(&hash), None).is_err());
        assert!(pair(&mut s, 1000, None, None).is_err());
        assert!(pair(&mut s, 1000, Some("x"), None).is_err());
        let new = pair(&mut s, 1000, Some(&hash), None).unwrap();
        assert_eq!(new.target, p.target);
        assert_ne!(new.device_key, p.device_key);
        let key = enrollment::key(&s.root, &new).unwrap();
        let secret = key.to_secret_hex();
        let raw: String = s
            .conn
            .query_row("SELECT GROUP_CONCAT(proof) FROM enrollments", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(!raw.contains(&secret));
        let path = s.root.join(format!("device-{}.key", new.request_id));
        assert!(hearth_client::Credentials::load(&path).is_err());
        assert!(hearth_client::load_broker_key(&path).is_err());
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(enrollment::key(&s.root, &new).is_err());
    }
}
