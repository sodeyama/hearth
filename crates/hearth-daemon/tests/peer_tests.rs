//! What two Guilds tell each other, and what they do not believe (RFC-0008).

use std::path::PathBuf;

use hearth_core::SecretKey;
use hearth_daemon::{Broker, GuildConfig, broker_key};
use tempfile::TempDir;

const HOME: &str = "guild.home.example";
const AWAY: &str = "guild.away.example";

fn key(seed: u8) -> SecretKey {
    SecretKey::from_seed([seed; 32])
}

/// A directory with the configuration of `HOME`, and what follows it.
fn guild_file(peers: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guild.toml");
    let text =
        format!("domain = \"{HOME}\"\ndata_dir = \"data\"\napproved_runtimes = []\n{peers}\n");
    std::fs::write(&path, text).unwrap();
    (dir, path)
}

fn peer(domain: &str, public_key: &str, more: &str) -> String {
    format!("[[peers]]\ndomain = \"{domain}\"\npublic_key = \"{public_key}\"\n{more}\n")
}

/// Why a configuration is refused. Empty if it is not.
fn refusal(peers: &str) -> String {
    let (_dir, path) = guild_file(peers);
    GuildConfig::load(&path).map_or_else(|err| err.to_string(), |_| String::new())
}

#[test]
fn every_peer_has_a_domain_and_a_key_of_its_own() {
    let [one, two] = [1, 2].map(|seed| key(seed).public_key());
    let away = peer(AWAY, &one, "");
    let other = "guild.other.example";
    assert_eq!(refusal(&away), "");
    assert_eq!(refusal(&format!("{away}{}", peer(other, &two, ""))), "");

    for (peers, reason) in [
        (peer(HOME, &one, ""), "this Guild itself"),
        (format!("{away}{}", peer(AWAY, &two, "")), "listed twice"),
        (format!("{away}{}", peer(other, &one, "")), "the same key"),
        // Neither may look like the other in a different spelling.
        (peer("Guild.away.example", &one, ""), "lowercase"),
        (peer("guild.away.example.", &one, ""), "not a domain"),
        (peer(AWAY, &one.to_uppercase(), ""), "malformed key"),
        // The ID of a member would let its owner speak for a Guild.
        (
            peer("github:bob@guild.away.example", &one, ""),
            "not a domain",
        ),
        (peer(AWAY, "ed25519:00", ""), "malformed key"),
        // An operator who limits a debt has to know that nothing does so yet.
        (
            peer(AWAY, &one, "credit_limit_ncu = 5.0"),
            "credit_limit_ncu",
        ),
    ] {
        let found = refusal(&peers);
        assert!(found.contains(reason), "{peers}: {found}");
    }
}

#[test]
fn the_url_of_a_broker_has_nothing_that_a_signature_would_miss() {
    let refused = |url: &str| {
        let broker = format!("broker = \"{url}\"");
        refusal(&peer(AWAY, &key(1).public_key(), &broker)).contains("broker must be a URL")
    };
    for good in [
        "https://hearth.away.example",
        "http://10.0.0.7:7717/hearth/",
    ] {
        assert!(!refused(good), "{good}");
    }
    for bad in [
        "hearth.away.example",
        "file:///etc/passwd",
        "https://user:secret@hearth.away.example",
        "https://hearth.away.example/?to=",
        "https://hearth.away.example/#",
    ] {
        assert!(refused(bad), "{bad}");
    }
}

#[test]
fn a_broker_keeps_its_key_and_does_not_peer_with_itself() {
    let (dir, path) = guild_file("");
    let data = dir.path().join("data");
    // A Guild without peers needs no key.
    drop(Broker::open(GuildConfig::load(&path).unwrap()).unwrap());
    assert!(!data.join("broker.key").exists());
    let own = broker_key(&data).unwrap().public_key();
    assert_eq!(broker_key(&data).unwrap().public_key(), own);

    let open = |public_key: &str| {
        let mut config = GuildConfig::load(&path).unwrap();
        config.peers = toml::from_str::<GuildConfig>(&format!(
            "domain = \"{HOME}\"\ndata_dir = \"\"\napproved_runtimes = []\n{}",
            peer(AWAY, public_key, "")
        ))
        .unwrap()
        .peers;
        Broker::open(config)
            .map(drop)
            .map_err(|err| err.to_string())
    };
    assert_eq!(open(&key(1).public_key()), Ok(()));
    let refused = open(&own).unwrap_err();
    assert!(refused.contains("our own broker"), "{refused}");
    assert_eq!(broker_key(&data).unwrap().public_key(), own);

    // A damaged key is the operator's to restore. A new one would be a stranger.
    std::fs::write(data.join("broker.key"), "").unwrap();
    assert!(broker_key(&data).is_err());
    assert!(open(&key(1).public_key()).is_err());
}
