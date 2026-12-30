use super::*;
mod capacity;
use crate::{GuildConfig, create_missing_broker_key};
use Operation::*;
use hearth_core::Identity;
use tempfile::TempDir;

fn home(domain: &str) -> (TempDir, Broker) {
    let dir = tempfile::tempdir().unwrap();
    let mut c: GuildConfig = toml::from_str(&format!(
        "domain='{domain}'\ndata_dir='.'\napproved_runtimes=[]"
    ))
    .unwrap();
    c.data_dir = dir.path().to_owned();
    create_missing_broker_key(&c.data_dir).unwrap();
    (dir, Broker::open(c).unwrap())
}

fn endpoint(domain: &str, key: String) -> Endpoint {
    Endpoint {
        guild: Guild {
            domain: domain.into(),
            key,
        },
        origin: format!("https://{domain}/"),
    }
}

fn offer(a: &Broker, index: u8, peer: Endpoint) -> Transcript {
    let key = a.operator().unwrap();
    let body = Invitation {
        id: hex::encode([index; 16]),
        initiator: endpoint(&a.config.domain, key.public_key()),
        recipient: peer,
        issued: 100,
        expires: 200,
        protocol: PROTOCOL.to_owned(),
    };
    Transcript {
        invitation: body.sign(&key).unwrap(),
        approvals: vec![],
        acknowledgements: vec![],
        endings: vec![],
    }
}

fn record(b: &Broker, doc: &Transcript, op: Operation, now: i64) -> Result<Transcript> {
    let terms = &doc.invitation.body;
    let home = b.invitation_home(&b.operator()?);
    let pin = &terms.endpoint(terms.side(&home).unwrap().other()).guild.key;
    b.record_at(doc, pin, &terms.reference(), op, || now)
}

fn read(b: &Broker, doc: &Transcript) -> Transcript {
    b.transact(|db| saved(db, &doc.invitation.body.id))
        .unwrap()
        .unwrap()
}

#[test]
fn a_notice_arriving_first_or_after_expiry_saves_only_the_terminal_evidence() {
    let (_left, a) = home("a.example");
    let (_right, b) = home("b.example");
    let peer = endpoint(&b.config.domain, b.operator().unwrap().public_key());
    let first = offer(&a, 1, peer.clone());
    record(&a, &first, Propose, 100).unwrap();
    let approved = record(&a, &first, Approve, 101).unwrap();
    let cancel = record(&a, &approved, End, 102).unwrap();
    let closed = record(&b, &cancel, Exchange, 103).unwrap();
    assert!(closed.approvals.is_empty() && closed.acknowledgements.is_empty());
    assert_eq!(record(&b, &cancel, Exchange, 104).unwrap(), closed);
    assert!(record(&b, &approved, Approve, 105).is_err());
    assert_eq!(read(&b, &first).phase(105), Phase::Closed);
    let next = offer(&a, 2, peer);
    record(&a, &next, Propose, 106).unwrap();
    let left = record(&a, &next, Approve, 107).unwrap();
    let right = record(&b, &left, Approve, 108).unwrap();
    let active = record(&a, &right, Exchange, 109).unwrap();
    assert_eq!(active.phase(109), Phase::Active);
    assert!(record(&b, &active, Exchange, 200).is_err());
    assert_eq!(read(&b, &next).phase(200), Phase::Expired);
    let notice = record(&a, &active, End, 201).unwrap();
    let ended = record(&b, &notice, Exchange, 202).unwrap();
    assert_eq!(ended.phase(202), Phase::Closed);
    assert_eq!(ended.acknowledgements, right.acknowledgements);
    assert!(record(&b, &active, Exchange, 203).is_err());
}

#[test]
fn a_crash_can_lose_a_reply_but_never_the_approvals_behind_it() {
    let (_left, a) = home("a.example");
    let (_right, b) = home("b.example");
    let peer = endpoint(&b.config.domain, b.operator().unwrap().public_key());
    let doc = offer(&a, 1, peer.clone());
    let proposed = record(&a, &doc, Propose, 100).unwrap();
    assert!(a.peer("b.example").is_none());
    assert!(record(&b, &proposed, Exchange, 101).is_err());
    assert!(
        b.record_at(
            &doc,
            "wrong",
            &doc.invitation.body.reference(),
            Approve,
            || 101
        )
        .is_err()
    );
    let a1 = record(&a, &proposed, Approve, 102).unwrap();
    b.transact(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER crash BEFORE UPDATE OF transcript ON introductions
           BEGIN SELECT RAISE(ABORT,'power loss'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(record(&b, &a1, Approve, 103).is_err());
    let saved = read(&b, &doc);
    assert_eq!(saved.phase(103), Phase::Agreed);
    assert!(saved.acknowledgements.is_empty());
    let config = b.config.clone();
    drop(b);
    let b = Broker::open(config).unwrap();
    let b1 = record(&b, &a1, Approve, 104).unwrap();
    assert_eq!(b1.approvals, saved.approvals);
    assert_eq!(b1.acknowledgements.len(), 1);
    assert_eq!(record(&b, &a1, Approve, 105).unwrap(), b1);
    let a2 = record(&a, &b1, Exchange, 106).unwrap();
    assert_eq!(a2.phase(106), Phase::Active);
    assert_eq!(read(&b, &doc).phase(106), Phase::Agreed);
    let b2 = record(&b, &a2, Exchange, 107).unwrap();
    assert_eq!(b2.phase(220), Phase::Active);
    assert!(a.peer("b.example").is_none() && b.peer("a.example").is_none());
    let closed = record(&b, &b2, End, 221).unwrap();
    assert!(record(&b, &a2, Exchange, 222).is_err());
    let other = record(&a, &closed, Exchange, 223).unwrap();
    assert_eq!(other.phase(223), Phase::Closed);
    assert!(record(&a, &b1, Exchange, 224).is_err());
    assert!(record(&a, &doc, Propose, 225).is_err());
    let mut fresh = offer(&a, 2, peer);
    let mut body = fresh.invitation.body;
    body.issued = 230;
    body.expires = 300;
    fresh.invitation = body.sign(&a.operator().unwrap()).unwrap();
    assert_eq!(
        record(&a, &fresh, Propose, 230).unwrap().phase(230),
        Phase::Pending
    );
}

#[test]
fn pending_slots_are_serialized_and_expiry_survives_a_clock_rollback() {
    let (_dir, a) = home("a.example");
    let peer = |i| {
        endpoint(
            &format!("b{i}.example"),
            SecretKey::from_seed([i; 32]).public_key(),
        )
    };
    for i in 1..=32 {
        let doc = offer(&a, i, peer(i));
        record(&a, &doc, Propose, 101).unwrap();
        assert_eq!(record(&a, &doc, Propose, 101).unwrap(), doc);
    }
    let last = offer(&a, 33, peer(33));
    assert!(record(&a, &last, Propose, 102).is_err());
    assert_eq!(a.transact(|db| Ok(table::pending(db)?)).unwrap(), PENDING);
    let first = offer(&a, 1, peer(1));
    record(&a, &first, End, 103).unwrap();
    let mut alias = peer(33);
    alias.guild.key = peer(2).guild.key;
    assert!(record(&a, &offer(&a, 34, alias), Propose, 104).is_err());
    let mut duplicate = peer(2);
    duplicate.guild.key = peer(33).guild.key;
    assert!(record(&a, &offer(&a, 35, duplicate), Propose, 104).is_err());
    record(&a, &last, Propose, 105).unwrap();
    assert!(record(&a, &last, Approve, 200).is_err());
    assert_eq!(a.transact(|db| Ok(table::pending(db)?)).unwrap(), 0);
    assert!(record(&a, &last, Approve, 199).is_err());
}

#[test]
fn introductions_respect_existing_keys_manual_peers_and_offline_authority() {
    let (_dir, a) = home("a.example");
    let key = SecretKey::from_seed([9; 32]).public_key();
    let peer = endpoint("b.example", key.clone());
    let doc = offer(&a, 1, peer);
    let mut c = a.config.clone();
    c.peers
        .push(toml::from_str(&format!("domain='b.example'\npublic_key='{key}'")).unwrap());
    let legacy = Broker::open(c).unwrap();
    assert!(record(&legacy, &doc, Propose, 101).is_err());
    let locked = controller::claim(&a.config.data_dir).unwrap();
    assert!(record(&a, &doc, Propose, 102).is_err());
    drop(locked);
    a.add_member(
        Identity::new("github:alice", &a.config.domain, key),
        Utc::now(),
    )
    .unwrap();
    assert!(record(&a, &doc, Propose, 103).is_err());
    assert_eq!(a.transact(|db| Ok(table::pending(db)?)).unwrap(), 0);
}
