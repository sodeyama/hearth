use super::{
    enrollment::{self, Enrollment},
    error::{Fault, Result},
    store::{self, Store},
};
use hearth_client::{ClientError, control::Reporter, device::ReportReply};
use rusqlite::{TransactionBehavior, params};

fn witness(db: &rusqlite::Connection, e: &Enrollment) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS observed_stops(
        nonce TEXT PRIMARY KEY REFERENCES enrollments(nonce),
        revision INTEGER NOT NULL CHECK(revision>0),challenge TEXT NOT NULL) STRICT;",
    )?;
    Ok(db
        .query_row(
            "SELECT challenge FROM observed_stops WHERE nonce=?1 AND revision=?2",
            params![e.pairing.request_id, e.closed],
            |row| row.get(0),
        )
        .optional()?)
}

fn accept_fence(
    db: &rusqlite::Connection,
    name: &str,
    e: &Enrollment,
    reply: &ReportReply,
    at: i64,
) -> Result<()> {
    if reply.revoked {
        return super::sharing::remote(db, name, at);
    }
    if reply.stop_revision == 0 {
        return Ok(());
    }
    let challenge = reply.challenge.as_deref().ok_or(Fault::InvalidResponse)?;
    let prior = witness(db, e)?;
    if reply.stop_revision == e.closed
        && let Some(saved) = prior
    {
        if challenge != saved {
            return Err(Fault::InvalidResponse);
        }
        return Ok(());
    }
    if db.execute(
        "INSERT INTO observed_stops(nonce,revision,challenge) VALUES(?1,?2,?3)
        ON CONFLICT(nonce) DO UPDATE SET revision=?2,challenge=?3 WHERE revision<?2",
        params![e.pairing.request_id, reply.stop_revision, challenge],
    )? != 1
    {
        return Err(Fault::Conflict);
    }
    if reply.stop_revision == e.closed && super::sharing::has_remote(db, name)? {
        return Ok(());
    }
    super::sharing::remote(db, name, at)
}

struct Attempt {
    instance: Option<String>,
    reporter: Reporter,
    sequence: u32,
    nonce: String,
    head: String,
    observed: u32,
    challenge: Option<String>,
    recover: bool,
}

fn begin(s: &mut Store, name: &str, periodic: bool, original: Option<&str>) -> Result<Attempt> {
    begin_bound(s, name, periodic, original, None)
}

fn begin_bound(
    s: &mut Store,
    name: &str,
    periodic: bool,
    original: Option<&str>,
    instance: Option<&str>,
) -> Result<Attempt> {
    let tx = s
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(id) = instance {
        super::supervisor::active(&tx, name, id)?
    }
    let (head, e) = enrollment::resolve(&tx, name, original)?;
    if e.state == "revoked" || periodic && e.state != "confirmed" {
        return Err(Fault::Unavailable);
    }
    if enrollment::configured(&tx, &s.root, name)? != e.url {
        return Err(Fault::Conflict);
    }
    let key = enrollment::key(&s.root, &e.pairing)?;
    let reporter = Reporter::new(&e.url, &e.pairing, key).map_err(|_| Fault::InvalidResponse)?;
    let challenge = witness(&tx, &e)?;
    let recover = challenge.is_none() && e.closed > e.confirmed;
    let observed = if challenge.is_some() {
        e.closed
    } else {
        e.confirmed
    };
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
        instance: instance.map(str::to_owned),
        reporter,
        sequence,
        nonce,
        head,
        observed,
        challenge,
        recover,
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
    if let Some(id) = &attempt.instance {
        super::supervisor::active(&tx, name, id)?
    }
    let (head, e) = enrollment::resolve(&tx, name, Some(&attempt.nonce))?;
    if head != attempt.head
        || e.state == "revoked"
        || e.pairing.request_id != attempt.nonce
        || attempt.sequence != e.sequence
        || (attempt.observed != e.closed && attempt.observed != e.confirmed)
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
    accept_fence(&tx, name, &e, reply, at)?;
    if head != attempt.nonce {
        enrollment::select(&tx, name, &attempt.nonce)?;
        store::record(&tx, name, "owner", at, "recover_enrollment", &attempt.nonce)?;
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

pub async fn periodic(worker: &super::supervisor::Worker) -> Result<Enrollment> {
    let mut s = worker.open()?;
    let attempt = begin_bound(&mut s, worker.name(), true, None, Some(worker.instance()))?;
    send(&mut s, worker.name(), attempt).await
}

pub async fn sync(s: &mut Store, name: &str) -> Result<Enrollment> {
    let attempt = begin(s, name, false, None)?;
    send(s, name, attempt).await
}

pub async fn recover(s: &mut Store, name: &str, original: &str) -> Result<Enrollment> {
    let attempt = begin(s, name, false, Some(original))?;
    send(s, name, attempt).await
}

async fn send(s: &mut Store, name: &str, attempt: Attempt) -> Result<Enrollment> {
    let reply = if attempt.recover {
        attempt
            .reporter
            .recover(attempt.sequence, attempt.observed)
            .await
    } else {
        attempt
            .reporter
            .report_with(
                attempt.sequence,
                attempt.observed,
                attempt.challenge.as_deref(),
            )
            .await
    }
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
            challenge: (stop_revision > 0).then(|| format!("ed25519:{stop_revision:0128x}")),
        }
    }

    #[tokio::test]
    async fn do_not_confirm_a_stop_before_saving_it_or_an_old_reply_after_a_lost_request() {
        let (_dir, mut s) = setup();
        let p = pair(&mut s, 10, None, None).unwrap();
        assert_eq!(pair(&mut s, 100, None, None).unwrap(), p);
        assert!(begin(&mut s, "lab", true, None).is_err());
        let first = begin(&mut s, "lab", false, None).unwrap();
        let second = begin(&mut s, "lab", false, None).unwrap();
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
        let next = begin(&mut s, "lab", true, None).unwrap();
        assert_eq!((next.sequence, next.observed), (3, 5));
        assert_eq!(next.challenge, answer(&p, 3, 5).challenge);
        let mut inconsistent = answer(&p, 3, 5);
        inconsistent.challenge = None;
        assert!(save(&mut s, "lab", &next, &inconsistent, 14).is_err());
        inconsistent.challenge = answer(&p, 3, 6).challenge;
        assert!(save(&mut s, "lab", &next, &inconsistent, 14).is_err());
        assert!(save(&mut s, "lab", &next, &answer(&p, 3, 4), 13).is_err());
        let ok = save(&mut s, "lab", &next, &answer(&p, 3, 5), 13).unwrap();
        assert_eq!(ok.summary()["acknowledged"], 5);
        let stops: u32 = s
            .conn
            .query_row("SELECT COUNT(*) FROM local_stops", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stops, 1);
        let revoke = begin(&mut s, "lab", true, None).unwrap();
        let mut reply = answer(&p, 4, 6);
        reply.revoked = true;
        let stopped = save(&mut s, "lab", &revoke, &reply, 14).unwrap();
        assert_eq!(stopped.state, "revoked");
        assert_eq!(stopped.summary()["acknowledged"], 5);
        assert!(begin(&mut s, "lab", false, None).is_err());
        assert!(pair(&mut s, 20, None, None).is_err());
        let mut replace = p.target.clone();
        replace.generation += 1;
        let new = pair(&mut s, 20, None, Some(replace)).unwrap();
        assert_ne!(p.device_key, new.device_key);
        assert_eq!(begin(&mut s, "lab", false, None).unwrap().observed, 0);
    }

    #[test]
    fn an_active_worker_cannot_be_redirected_or_save_after_shutdown() {
        use crate::setup::supervisor::Lease;
        use std::os::unix::fs::symlink;
        let (dir, mut s) = setup();
        let doc = pair(&mut s, 10, None, None).unwrap();
        let first = begin(&mut s, "lab", false, None).unwrap();
        save(&mut s, "lab", &first, &answer(&doc, 1, 0), 11).unwrap();
        let alias = dir.path().join("alias");
        symlink(dir.path(), &alias).unwrap();
        let service = Lease::acquire(
            Store::open(&alias.join("state"), false).unwrap(),
            "lab",
            Role::Worker,
            None,
            12,
        )
        .unwrap();
        let worker = service.worker("lab").unwrap();
        let (_other, mut different) = setup();
        pair(&mut different, 10, None, None).unwrap();
        std::fs::remove_file(&alias).unwrap();
        symlink(different.root.parent().unwrap(), &alias).unwrap();
        let mut bound = worker.open().unwrap();
        assert_eq!(bound.root, s.root);
        assert_ne!(bound.installation, different.installation);
        let id = worker.instance();
        assert!(begin_bound(&mut different, "lab", true, None, Some(id)).is_err());
        let intent = begin_bound(&mut bound, "lab", true, None, Some(id)).unwrap();
        service.finish(true, 13).unwrap();
        assert!(save(&mut bound, "lab", &intent, &answer(&doc, 2, 1), 13).is_err());
        assert!(worker.open().is_err());
        assert!(begin_bound(&mut bound, "lab", true, None, Some(id)).is_err());
        assert_eq!(
            enrollment::latest(&s.conn, "lab").unwrap().unwrap().closed,
            0
        );
        assert_eq!(
            enrollment::latest(&different.conn, "lab")
                .unwrap()
                .unwrap()
                .sequence,
            0
        );
    }

    #[test]
    fn acquire_a_challenge_before_advancing_an_unconfirmed_legacy_revision() {
        let (_dir, mut s) = setup();
        let p = pair(&mut s, 10, None, None).unwrap();
        s.conn
            .execute(
                "UPDATE enrollments SET closed=7,confirmed=4,state='confirmed'",
                [],
            )
            .unwrap();
        let attempt = begin(&mut s, "lab", true, None).unwrap();
        assert_eq!(attempt.observed, 4);
        assert!(attempt.challenge.is_none() && attempt.recover);
        let saved = save(&mut s, "lab", &attempt, &answer(&p, 1, 7), 20).unwrap();
        assert_eq!(saved.confirmed, 4);
        let next = begin(&mut s, "lab", true, None).unwrap();
        assert_eq!(next.observed, 7);
        assert_eq!(next.challenge, answer(&p, 1, 7).challenge);
        assert!(!next.recover);
        s.conn.execute("DELETE FROM observed_stops", []).unwrap();
        let older = begin(&mut s, "lab", true, None).unwrap();
        assert!(older.recover);
        save(&mut s, "lab", &older, &answer(&p, 3, 7), 21).unwrap();
        assert_eq!(
            s.conn
                .query_row(
                    "SELECT COUNT(*) FROM local_stops WHERE mode='remote'",
                    [],
                    |r| r.get::<_, u32>(0)
                )
                .unwrap(),
            1
        );
        let newer = begin(&mut s, "lab", true, None).unwrap();
        save(&mut s, "lab", &newer, &answer(&p, 4, 8), 22).unwrap();
        assert_eq!(
            s.conn
                .query_row(
                    "SELECT COUNT(*) FROM local_stops WHERE mode='remote'",
                    [],
                    |r| r.get::<_, u32>(0)
                )
                .unwrap(),
            2
        );
    }

    #[test]
    fn recover_an_expired_pairing_only_after_proving_the_same_pending_binding() {
        let (_dir, mut s) = setup();
        let old = pair(&mut s, 10, None, None).unwrap();
        let new = pair(&mut s, 1000, Some(&old.fingerprint()), None).unwrap();
        let attempt = begin(&mut s, "lab", false, Some(&old.request_id)).unwrap();
        assert!(save(&mut s, "lab", &attempt, &answer(&new, 1, 0), 1001).is_err());
        assert_eq!(
            enrollment::latest(&s.conn, "lab").unwrap().unwrap().pairing,
            new
        );
        let last = pair(&mut s, 2000, Some(&new.fingerprint()), None).unwrap();
        assert!(save(&mut s, "lab", &attempt, &answer(&old, 1, 0), 2001).is_err());
        let attempt = begin(&mut s, "lab", false, Some(&old.request_id)).unwrap();
        let recovered = save(&mut s, "lab", &attempt, &answer(&old, 2, 3), 2002).unwrap();
        assert_eq!(recovered.pairing, old);
        assert_eq!(recovered.state, "confirmed");
        let mut s = Store::open(&s.root, false).unwrap();
        assert!(begin(&mut s, "lab", false, Some(&last.request_id)).is_err());
        let current = begin(&mut s, "lab", true, None).unwrap();
        assert_eq!(current.observed, 3);
        assert_eq!(current.nonce, old.request_id);
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM enrollments", [], |r| r
                    .get::<_, u32>(0))
                .unwrap(),
            3
        );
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
        let (head, prior) = enrollment::resolve(&s.conn, "lab", Some(&p.request_id)).unwrap();
        assert_eq!(head, new.request_id);
        assert_eq!(prior.pairing, p);
        assert!(enrollment::resolve(&s.conn, "lab", Some(&"0".repeat(32))).is_err());
        assert_eq!(
            enrollment::latest(&s.conn, "lab").unwrap().unwrap().pairing,
            new
        );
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
