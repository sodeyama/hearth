use super::*;
use crate::create_missing_broker_key;
use hearth_core::SecretKey;

fn guild(dir: &Path) -> PathBuf {
    let file = dir.join("guild.toml");
    std::fs::write(
        &file,
        "domain='home.example'\ndata_dir='data'\napproved_runtimes=[]\n",
    )
    .unwrap();
    create_missing_broker_key(&dir.join("data")).unwrap();
    file
}

#[test]
fn the_first_manual_account_and_private_setup_respect_the_last_serving_domain() {
    let dir = tempfile::tempdir().unwrap();
    let file = guild(dir.path());
    let cfg = GuildConfig::load(&file).unwrap();
    let home = Broker::open(cfg.clone()).unwrap();
    home.serving_audience().unwrap();
    let mut other = cfg.clone();
    other.domain = "other.example".into();
    let pin = crate::broker_key(&cfg.data_dir).unwrap().public_key();
    assert!(Broker::check_private_home(&other, &pin).is_err());
    let wrong = Broker::open(other.clone()).unwrap();
    let member = |cfg: &GuildConfig| {
        hearth_core::Identity::new(
            "github:first",
            &cfg.domain,
            SecretKey::from_seed([9; 32]).public_key(),
        )
    };
    assert!(
        wrong
            .add_member(member(&other), chrono::Utc::now())
            .is_err()
    );
    assert!(wrong.with_device_control().is_err());
    home.add_member(member(&cfg), chrono::Utc::now()).unwrap();
    home.with_device_control()
        .unwrap()
        .serving_audience()
        .unwrap();
}

#[test]
fn an_older_audience_cannot_be_used_while_offline() {
    let dir = tempfile::tempdir().unwrap();
    let file = guild(dir.path());
    let current = GuildConfig::load(&file).unwrap();
    let stale = Broker::open(current.clone()).unwrap();
    stale.serving_audience().unwrap();
    stale.admission_home().unwrap();
    let old = std::fs::read_to_string(&file).unwrap();
    let peer = SecretKey::from_seed([7; 32]).public_key();
    let updated =
        format!("{old}[[peers]]\ndomain='peer.example'\npublic_key='{peer}'\nclosing=true\n");
    {
        let first = Broker::open_operator(&file).unwrap();
        first.admission_home().unwrap();
        std::fs::write(&file, &updated).unwrap();
        assert!(first.admission_home().is_err());
        assert!(Broker::open_operator(&file).is_err());
    }
    let next = Broker::open(GuildConfig::load(&file).unwrap()).unwrap();
    assert!(next.admission_home().is_err());
    next.serving_audience().unwrap();
    assert!(stale.admission_home().is_err());
    assert!(
        Broker::open_profile_operator(current)
            .unwrap()
            .admission_home()
            .is_err()
    );
    Broker::open_operator(&file)
        .unwrap()
        .admission_home()
        .unwrap();
    std::fs::write(&file, old).unwrap();
    assert!(
        Broker::open_operator(&file)
            .unwrap()
            .admission_home()
            .is_err()
    );
}

#[test]
fn an_active_controller_prevents_migration_and_an_upgrade_needs_its_real_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let file = guild(dir.path());
    let cfg = GuildConfig::load(&file).unwrap();
    let db = cfg.data_dir.join("guild.db");
    let conn = store::open(&db).unwrap();
    conn.execute_batch("DROP TABLE controller_audience; PRAGMA user_version=29;")
        .unwrap();
    let serving = controller::claim(&cfg.data_dir).unwrap();
    assert!(Broker::open_operator(&file).is_err());
    let version = || {
        conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap()
    };
    assert_eq!(version(), 29);
    drop(serving);
    assert!(
        Broker::open_operator(&file)
            .unwrap()
            .admission_home()
            .is_err()
    );
    assert!(version() >= 30);
    let broker = Broker::open(cfg).unwrap();
    broker.serving_audience().unwrap();
    Broker::open_operator(&file)
        .unwrap()
        .admission_home()
        .unwrap();
}
