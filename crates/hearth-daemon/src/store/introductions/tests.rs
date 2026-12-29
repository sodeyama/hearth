use super::*;
use crate::{Broker, PeerBroker, create_missing_broker_key, http::controller, store};
use hearth_core::{Identity, SecretKey};

fn home(dir: &std::path::Path) -> GuildConfig {
    let mut c: GuildConfig = toml::from_str(
        r#"
    domain = "local.example"
    data_dir = "."
    approved_runtimes=[]
    "#,
    )
    .unwrap();
    c.data_dir = dir.to_path_buf();
    create_missing_broker_key(&c.data_dir).unwrap();
    c
}

fn manual_peer(home: &GuildConfig, domain: &str, key: &str) -> GuildConfig {
    let mut c = home.clone();
    c.peers.push(
        toml::from_str(&format!(
            "domain='{domain}'\npublic_key='{key}'\nbroker='https://{domain}/'"
        ))
        .unwrap(),
    );
    c
}

#[test]
fn an_offline_decision_cannot_race_peer_visits() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let peer = SecretKey::from_seed([4; 32]).public_key();
    let c = manual_peer(&home(dir), "away.example", &peer);
    let first = PeerBroker::new(&c, "away.example").unwrap();
    let second = PeerBroker::new(&c, "away.example").unwrap();
    assert!(controller::peers(dir, true).is_err());
    drop(first);
    assert!(controller::peers(dir, true).is_err());
    drop(second);
    let guard = controller::peers(dir, true).unwrap();
    assert!(PeerBroker::new(&c, "away.example").is_err());
    drop(guard);
    assert!(PeerBroker::new(&c, "away.example").is_ok());
}

#[test]
fn a_manual_entry_or_a_second_role_cannot_reuse_an_introduction() {
    let temp = tempfile::tempdir().unwrap();
    let c = home(temp.path());
    let peer = SecretKey::from_seed([4; 32]).public_key();
    let unrelated = SecretKey::from_seed([5; 32]).public_key();
    let existing = manual_peer(&c, "away.example", &peer);
    let db = store::open(&c.data_dir.join("guild.db")).unwrap();
    let opened = Broker::open(existing.clone()).unwrap();
    opened.check_manual_peers().unwrap();
    db.execute(
        "INSERT INTO introductions VALUES ('id','away.example',?1,'pending',100,X'00')",
        [&peer],
    )
    .unwrap();
    assert!(opened.check_manual_peers().is_err());
    assert!(store::devices::reserved(&db, &peer).unwrap());
    assert!(store::devices::taken(&db, &peer).unwrap());
    assert!(store::devices::controller_taken(&db, &peer).unwrap());
    assert!(!store::devices::taken(&db, &unrelated).unwrap());
    for phase in ["pending", "agreed", "active", "closed", "expired"] {
        db.execute("UPDATE introductions SET phase=?1", [phase])
            .unwrap();
        for other in [
            existing.clone(),
            manual_peer(&c, "away.example", &unrelated),
            manual_peer(&c, "alias.example", &peer),
        ] {
            assert!(PeerBroker::new(&other, &other.peers[0].domain).is_err());
            assert!(Broker::open(other).is_err());
        }
        let independent = manual_peer(&c, "third.example", &unrelated);
        assert!(PeerBroker::new(&independent, "third.example").is_ok());
        Broker::open(independent)
            .unwrap()
            .check_manual_peers()
            .unwrap();
    }
    let b = Broker::open(c.clone()).unwrap();
    let member = |key| Identity::new("github:alice", &c.domain, key);
    assert!(b.add_member(member(&peer), chrono::Utc::now()).is_err());
    b.add_member(member(&unrelated), chrono::Utc::now())
        .unwrap();
}
