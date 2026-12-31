use super::*;
mod archive;
mod attempt;
mod capacity;
mod cessation;
mod consent;
mod directory;
mod dispatch;
mod live;
mod overview;
mod queue;
mod race;
mod receipt;
mod retire;
mod scoped;
mod start;
mod stop;
mod trial;
mod trial_dispatch;
use crate::{GuildConfig, create_missing_broker_key};
use chrono::{DateTime, Utc};
use hearth_client::{
    device::{Pairing, Target},
    introduction::Guild,
    managed::{Binding, Enrollment},
};
use hearth_core::{Identity, SecretKey};

const BASE: i64 = 1_700_000_000_000;
fn key(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}
fn id(n: u8) -> String {
    format!("{n:02x}").repeat(16)
}
fn hash(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}
fn instant(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap()
}

struct Lab {
    broker: Broker,
    owner: Account,
    _dir: tempfile::TempDir,
}

impl Lab {
    fn new() -> Self {
        Self::for_domain("home.example")
    }
    fn for_domain(domain: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg: GuildConfig =
            toml::from_str("domain='home.example'\ndata_dir='.'\napproved_runtimes=[]").unwrap();
        cfg.domain = domain.to_owned();
        cfg.data_dir = dir.path().to_owned();
        cfg.approved_runtimes = vec![
            format!("hearth/mlx-lm@sha256:{}", hash(12)),
            crate::MlxRuntime::reference(),
        ];
        let controller = create_missing_broker_key(dir.path()).unwrap();
        let broker = Broker::open(cfg).unwrap().with_device_control().unwrap();
        broker.serving_audience().unwrap();
        let member = Identity::new("github:alice", domain, key(2).public_key());
        let owner = Account {
            guild: Guild {
                domain: member.guild_domain.clone(),
                key: controller.public_key(),
            },
            member: member.canonical_id(),
            key: member.public_key.clone(),
        };
        broker.add_member(member, instant(BASE - 30_000)).unwrap();
        Self {
            broker,
            owner,
            _dir: dir,
        }
    }
    fn install(&self, n: u8) -> (Host, Registration) {
        self.install_for(
            n,
            &self.owner,
            &key(2),
            &key(n + 30),
            &key(n + 3),
            &key(n + 50),
        )
    }

    fn install_for(
        &self,
        n: u8,
        owner: &Account,
        member: &SecretKey,
        control: &SecretKey,
        execution: &SecretKey,
        enforcer: &SecretKey,
    ) -> (Host, Registration) {
        let p = Pairing::issue(
            &owner.member,
            &owner.guild.key,
            Target {
                id: id(n),
                generation: 1,
            },
            &id(n + 1),
            control,
            BASE / 1000 - 10,
        )
        .unwrap();
        self.broker
            .transact(|db| {
                assert!(store::devices::insert(
                    db,
                    &p,
                    &serde_json::to_string(&p).unwrap(),
                    BASE / 1000 - 8
                )?);
                db.execute(
                    "UPDATE owner_devices SET last_seen_s=?1 WHERE id=?2 AND generation=?3",
                    params![BASE / 1000, p.target.id, p.target.generation],
                )?;
                Ok(())
            })
            .unwrap();
        let host = Host {
            owner: owner.clone(),
            device: hearth_client::managed::Device {
                target: p.target.clone(),
                pairing: p.fingerprint(),
                execution: execution.public_key(),
            },
            enforcer: enforcer.public_key(),
            pool: hash(n + 60),
            instance: id(n + 70),
        };
        let binding = Binding {
            host: host.clone(),
            control: p.device_key.clone(),
            id: id(n + 80),
            issued: BASE,
            expires: BASE + 900_000,
        }
        .sign(execution)
        .unwrap();
        let approval = Enrollment {
            binding: binding.body.reference(),
            issued: BASE + 1,
        }
        .sign(member)
        .unwrap();
        (
            host,
            Registration {
                pairing: p,
                binding,
                approval,
            },
        )
    }
}

#[test]
fn replay_cannot_replace_a_device_or_start_offering_capacity() {
    let lab = Lab::new();
    let (pin, proof) = lab.install(1);
    let broker = &lab.broker;
    assert!(broker.enroll_execution_at(&pin, &proof, || BASE).is_err());
    assert!(
        broker
            .enroll_execution_at(&pin, &proof, || {
                assert!(broker.db.try_lock().is_err());
                BASE + 900_000
            })
            .is_err()
    );
    assert!(
        broker
            .enroll_execution_at(&pin, &proof, || BASE + 2)
            .unwrap()
    );
    assert!(
        !broker
            .enroll_execution_at(&pin, &proof, || BASE + 900_001)
            .unwrap()
    );
    let mut changed = proof.clone();
    changed.binding.body.host.instance = id(111);
    changed.binding = changed.binding.body.sign(&key(4)).unwrap();
    changed.approval.body.binding = changed.binding.body.reference();
    changed.approval = changed.approval.body.sign(&key(2)).unwrap();
    assert!(
        broker
            .enroll_execution_at(&changed.binding.body.host, &changed, || BASE + 3)
            .is_err()
    );
    broker
        .transact(|db| {
            assert_eq!(
                db.query_row("SELECT COUNT(*) FROM managed_permissions", [], |r| r
                    .get::<_, u32>(0))?,
                0
            );
            store::devices::revoke(db, &pin.owner.member, &pin.device.target, BASE / 1000 + 1)?;
            Ok(())
        })
        .unwrap();
    assert!(
        broker
            .enroll_execution_at(&pin, &proof, || BASE + 2000)
            .is_err()
    );
    for role in [4, 51] {
        let member = Identity::new("github:bob", "home.example", key(role).public_key());
        assert!(broker.add_member(member, instant(BASE + 3000)).is_err());
    }
}

#[test]
fn adding_a_manual_partner_cannot_reuse_a_member_key() {
    let lab = Lab::new();
    let peer = |public: &str| -> crate::PeerConfig {
        toml::from_str(&format!(
            "domain='other.example'\npublic_key='{public}'\nbroker='https://other.example/'"
        ))
        .unwrap()
    };
    let mut cfg = lab.broker.config.clone();
    cfg.peers.push(peer(&lab.owner.key));
    lab.broker
        .transact(|db| {
            assert!(active(db, &lab.owner, &cfg.peers).is_err());
            active(db, &lab.owner, &[peer(&key(198).public_key())])
        })
        .unwrap();
    drop(lab.broker);
    assert!(matches!(
        Broker::open(cfg.clone()),
        Err(crate::broker::OpenError::Config(_))
    ));
    cfg.peers[0] = peer(&key(198).public_key());
    Broker::open(cfg).unwrap();
}

#[test]
fn prior_membership_and_a_different_enforcer_prevent_enrollment() {
    let lab = Lab::new();
    let (pin, proof) = lab.install(1);
    let now = instant(BASE + 1);
    let identity = Identity::new("github:bob", "home.example", pin.device.execution.clone());
    lab.broker.add_member(identity, now).unwrap();
    assert!(
        lab.broker
            .enroll_execution_at(&pin, &proof, || BASE + 2)
            .is_err()
    );
    let (mut other, proof) = lab.install(2);
    other.enforcer = pin.enforcer.clone();
    assert!(
        lab.broker
            .enroll_execution_at(&other, &proof, || BASE + 2)
            .is_err()
    );
    let (third, proof) = lab.install(3);
    assert!(
        lab.broker
            .enroll_execution_at(&third, &proof, || BASE + 3)
            .unwrap()
    );
}

#[test]
fn execution_enrollment_requires_fresh_control_evidence_until_the_first_commit() {
    let lab = Lab::new();
    let (pin, proof) = lab.install(1);
    let broker = &lab.broker;
    let request = |now| broker.enroll_execution_at(&pin, &proof, || now);
    let update = |seen: Option<i64>, stop: u32, closed: u32| {
        broker
            .transact(|db| {
                db.execute(
                    "UPDATE owner_devices SET last_seen_s=?1,stop_revision=?2,closed_through=?3",
                    params![seen, stop, closed],
                )?;
                Ok(())
            })
            .unwrap()
    };
    let clock = BASE / 1000;
    update(None, 0, 0);
    assert!(request(BASE + 2).is_err());
    update(Some(clock + 1), 0, 0);
    assert!(request(BASE + 2).is_err());
    update(Some(clock), 1, 0);
    assert!(request(BASE + 2).is_err());
    update(Some(clock), 1, 1);
    let end = BASE + hearth_client::device::FRESH * 1000;
    assert!(request(end).is_err());
    assert!(request(end - 1).unwrap());
    update(None, 2, 1);
    assert!(!request(end + 1).unwrap());
    assert_eq!(broker.enrollment_time(&pin, &proof).unwrap(), end - 1);
}
