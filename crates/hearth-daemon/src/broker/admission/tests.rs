use super::*;
use crate::create_missing_broker_key;
use Choice::{Approve, Decline};
use tempfile::TempDir;

fn home() -> (TempDir, Broker, Home) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg: GuildConfig = toml::from_str(
        r#"
        domain="home.example"
        data_dir="test"
        approved_runtimes=[]
    "#,
    )
    .unwrap();
    cfg.data_dir = dir.path().to_owned();
    let key = create_missing_broker_key(dir.path()).unwrap();
    let pin = Home {
        domain: cfg.domain.clone(),
        key: key.public_key(),
    };
    (dir, Broker::open(cfg).unwrap(), pin)
}

fn request(home: &Home, seed: u8, id: u8, handle: &str) -> Signed<Application> {
    let k = SecretKey::from_seed([seed; 32]);
    Application {
        id: hex::encode([id; 16]),
        home: home.clone(),
        handle: format!("github:{handle}"),
        member_key: k.public_key(),
        audience: vec![],
        issued: 100,
        expires: 300,
    }
    .sign(&k)
    .unwrap()
}
fn decide(
    b: &Broker,
    app: &Signed<Application>,
    choice: Choice,
    at: i64,
) -> Result<Signed<Decision>> {
    b.decide_at(app, &app.body.reference(), choice, || {
        DateTime::from_timestamp(at, 0).unwrap()
    })
}

fn count(b: &Broker) -> usize {
    b.members(DateTime::from_timestamp(500, 0).unwrap())
        .unwrap()
        .len()
}

#[test]
fn a_lost_reply_is_recoverable_but_cannot_reinstate_the_member() {
    let (_dir, b, h) = home();
    let app = request(&h, 1, 1, "alice");
    let first = decide(&b, &app, Approve, 101).unwrap();
    let cfg = b.config().clone();
    b.transact(|db| {
        db.execute("UPDATE members SET suspended=1,open_cases=2,ncu=-10.0", [])?;
        Ok(())
    })
    .unwrap();
    drop(b);
    let b = Broker::open(cfg).unwrap();
    let replay = decide(&b, &app, Approve, 301).unwrap();
    assert_eq!(first, replay);
    assert!(first.matches(&app, &h, &app.body.member_key, 301));
    assert!(decide(&b, &app, Decline, 301).is_err());
    assert_eq!(count(&b), 1);
    let who = b
        .members(DateTime::from_timestamp(500, 0).unwrap())
        .unwrap()
        .remove(0);
    assert!(who.suspended);
    assert_eq!(who.open_cases, 2);
    assert_eq!(who.balance_ncu, -10.0);
}

#[test]
fn a_refusal_has_no_account_and_a_fresh_application_cannot_alias_one() {
    let (_dir, b, h) = home();
    let app = request(&h, 1, 1, "alice");
    let no = decide(&b, &app, Decline, 100).unwrap();
    assert_eq!(decide(&b, &app, Decline, 101).unwrap(), no);
    assert!(decide(&b, &app, Approve, 102).is_err());
    assert!(decide(&b, &request(&h, 2, 1, "bill"), Approve, 103).is_err());
    assert_eq!(count(&b), 0);
    decide(&b, &request(&h, 1, 2, "alice"), Approve, 104).unwrap();
    assert!(decide(&b, &request(&h, 3, 3, "Alice"), Approve, 104).is_err());
    assert!(decide(&b, &request(&h, 1, 4, "bill"), Approve, 104).is_err());
    assert_eq!(count(&b), 1);
}

#[test]
fn an_expired_application_does_not_revive_after_clock_rollback() {
    let (_dir, b, h) = home();
    let app = request(&h, 1, 1, "alice");
    assert!(decide(&b, &app, Approve, 99).is_err());
    assert!(decide(&b, &app, Approve, 300).is_err());
    let cfg = b.config().clone();
    drop(b);
    let b = Broker::open(cfg).unwrap();
    assert!(decide(&b, &app, Approve, 299).is_err());
    assert_eq!(count(&b), 0);
}

#[test]
fn the_decision_and_account_are_atomic_and_offline() {
    let (_dir, b, h) = home();
    let app = request(&h, 1, 1, "alice");
    let claim = crate::http::controller::claim(&b.config().data_dir).unwrap();
    assert!(decide(&b, &app, Approve, 100).is_err());
    drop(claim);
    b.transact(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER interrupted BEFORE INSERT ON member_decisions
            BEGIN SELECT RAISE(ABORT,'power loss'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(decide(&b, &app, Approve, 101).is_err());
    assert_eq!(count(&b), 0);
    b.transact(|db| {
        db.execute_batch("DROP TRIGGER interrupted")?;
        Ok(())
    })
    .unwrap();
    assert!(decide(&b, &app, Approve, 100).is_err());
    decide(&b, &app, Approve, 101).unwrap();
    assert_eq!(count(&b), 1);
}

#[test]
fn a_changed_partner_list_or_different_broker_needs_a_new_application() {
    let (_dir, b, h) = home();
    let app = request(&h, 1, 1, "alice");
    let mut config = b.config().clone();
    config.peers.push(
        toml::from_str(&format!(
            "domain='west.example'\npublic_key='{}'",
            SecretKey::from_seed([42; 32]).public_key()
        ))
        .unwrap(),
    );
    let other = Broker::open(config).unwrap();
    assert!(decide(&other, &app, Approve, 100).is_err());
    let mut changed = app.body;
    changed.audience = other.audience();
    let fresh = changed.sign(&SecretKey::from_seed([1; 32])).unwrap();
    assert!(
        b.decide_at(&fresh, &fresh.body.reference(), Approve, || {
            DateTime::from_timestamp(101, 0).unwrap()
        })
        .is_err()
    );
    let mut wrong = fresh.body.clone();
    wrong.home.key = SecretKey::from_seed([4; 32]).public_key();
    assert!(
        decide(
            &other,
            &wrong.sign(&SecretKey::from_seed([1; 32])).unwrap(),
            Approve,
            101
        )
        .is_err()
    );
    assert_eq!(count(&other), 0);
    decide(&other, &fresh, Approve, 102).unwrap();
    assert_eq!(count(&other), 1);
}
