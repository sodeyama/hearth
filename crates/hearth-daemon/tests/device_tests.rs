mod home;

use chrono::Duration;
use hearth_client::device::{Command, MAX_DEVICES, OwnerRequest, Pairing, Response, Scope, Target};
use hearth_core::{Identity, SecretKey};
use hearth_daemon::{Broker, BrokerError, broker_key};
use home::{Home, Node, guild, open, signed, t0};

fn pin(h: &Home) -> String {
    broker_key(&h.config.data_dir).unwrap().public_key()
}
fn pairing(h: &Home, id: u8, generation: u32, seed: u8) -> Pairing {
    Pairing::issue(
        &h.alice.id(),
        &pin(h),
        Target {
            id: format!("{id:032x}"),
            generation,
        },
        &format!("{seed:032x}"),
        &SecretKey::from_seed([seed; 32]),
        t0().timestamp(),
    )
    .unwrap()
}
fn confirm(doc: &Pairing) -> Command {
    Command::Confirm {
        pairing: Box::new(doc.clone()),
    }
}
fn send(h: &Home, b: &Broker, n: &Node, command: Command) -> Result<Response, BrokerError> {
    b.owner_control(
        &n.id(),
        &signed(t0()),
        &OwnerRequest {
            version: 1,
            broker_key: pin(h),
            command,
        },
        t0(),
    )
    .map(|r| r.data)
}
fn revoke(p: &Pairing) -> Command {
    Command::Revoke {
        target: p.target.clone(),
    }
}
fn stop(n: u8, doc: Option<&Pairing>) -> Command {
    let scope = doc.map_or(Scope::All, |p| Scope::One {
        target: p.target.clone(),
    });
    Command::Stop {
        request_id: format!("{n:032x}"),
        scope,
    }
}

#[test]
fn a_managed_controller_checks_the_loaded_private_and_federation_signers() {
    for peers in [true, false] {
        let h = home::guild_with(0, |cfg| {
            if !peers {
                cfg.peers.clear()
            }
        });
        let digest = hearth_client::auth::sha256_hex(pin(&h).as_bytes());
        let other = hearth_client::auth::sha256_hex(b"another broker");
        let start = |private, expected: &str| {
            open(&h.config).with_managed_credentials(private, Some(expected))
        };
        assert!(start(true, &other).is_err());
        assert!(start(false, &other).is_err());
        assert!(
            open(&h.config)
                .with_managed_credentials(true, None)
                .is_err()
        );
        assert_eq!(start(false, &digest).is_ok(), peers);
        assert!(start(true, &digest).is_ok());
    }
}

#[test]
fn an_administrator_cannot_register_the_running_broker_as_a_member() {
    for configured in [true, false] {
        let h = home::guild_with(0, |cfg| {
            if !configured {
                cfg.peers.clear()
            }
        });
        let server = open(&h.config).with_device_control().unwrap();
        let operator = open(&h.config);
        let attempt =
            |key: &str| operator.add_member(Identity::new("github:extra", home::HOME, key), t0());
        assert!(attempt(&pin(&h)).is_err());
        if let Some(peer) = h.config.peers.first() {
            assert!(attempt(&peer.public_key).is_err());
        }
        attempt(&SecretKey::from_seed([82; 32]).public_key()).unwrap();
        drop(server);
        open(&h.config).with_device_control().unwrap();
    }
}

#[test]
fn an_expired_unsigned_claim_cannot_block_housekeeping_forever() {
    let h = guild(4);
    h.submit(&home::manifest("remote", 1));
    h.lend(&home::bob(), t0()).unwrap();
    let key = pin(&h);
    let ready = || Broker::check_private_home(&h.config, &key);
    h.db()
        .execute(
            "UPDATE leases SET worker_key=?1,expires_at=?2",
            rusqlite::params![key, i64::MAX],
        )
        .unwrap();
    assert!(ready().is_err());
    assert!(open(&h.config).with_device_control().is_err());
    h.db()
        .execute("UPDATE leases SET granted_at=1,expires_at=2", [])
        .unwrap();
    ready().unwrap();
    open(&h.config).with_device_control().unwrap();
}

#[test]
fn a_remote_lease_cannot_claim_the_key_needed_to_restart_private_control() {
    for pinned in [false, true] {
        let h = guild(4);
        h.submit(&home::manifest("remote", 1));
        if pinned {
            open(&h.config).with_device_control().unwrap();
        }
        let mut visitor = home::bob();
        for key in [pin(&h), h.config.peers[0].public_key.clone()] {
            visitor.identity.public_key = key;
            assert!(h.try_lend(&visitor, t0()).is_err());
        }
        assert_eq!(h.read::<u32>("SELECT count(*) FROM leases"), 0);
        assert!(h.lend(&home::bob(), t0()).is_some());
        open(&h.config).with_device_control().unwrap();
    }
}

#[test]
fn a_foreign_execution_key_is_unavailable_during_its_lease_or_after_a_signed_result() {
    for complete in [false, true] {
        let h = guild(4);
        h.submit(&home::manifest("remote", 1));
        let worker = home::bob();
        let lease = h.lend(&worker, t0()).unwrap();
        let b = open(&h.config).with_device_control().unwrap();
        let proof = pairing(&h, 11, 1, 20);
        assert_eq!(proof.device_key, worker.key.public_key());
        let register = || send(&h, &b, &h.alice, confirm(&proof));
        assert!(register().is_err());
        if complete {
            h.finish(&worker, &lease, t0());
            assert!(register().is_err());
        } else {
            h.give_up(&worker.holder(), &lease, t0());
            register().unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn preflight_checks_the_database_entry_after_resolving_the_storage_directory() {
    let h = guild(0);
    let pin = pin(&h);
    let b = open(&h.config).with_device_control().unwrap();
    drop(b);
    let root = tempfile::tempdir().unwrap();
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(root.path(), &alias).unwrap();
    let mut cfg = h.config.clone();
    cfg.data_dir = alias.join("controller");
    std::fs::create_dir(&cfg.data_dir).unwrap();
    let db = cfg.data_dir.join("guild.db");
    Broker::check_private_home(&cfg, &pin).unwrap();
    std::os::unix::fs::symlink(h.config.data_dir.join("guild.db"), &db).unwrap();
    assert!(Broker::check_private_home(&cfg, &pin).is_err());
    std::fs::rename(&db, cfg.data_dir.join("alias.db")).unwrap();
    std::fs::copy(h.config.data_dir.join("guild.db"), &db).unwrap();
    Broker::check_private_home(&cfg, &pin).unwrap();
}

#[test]
fn control_is_bound_to_the_first_private_domain_and_broker() {
    let h = guild(0);
    let pin = pin(&h);
    let b = open(&h.config).with_device_control().unwrap();
    send(&h, &b, &h.alice, confirm(&pairing(&h, 11, 1, 82))).unwrap();
    let mut other = h.config.clone();
    other.domain = "elsewhere.example".into();
    assert!(Broker::check_private_home(&other, &pin).is_err());
    assert!(open(&other).with_device_control().is_err());
    assert!(
        Broker::check_private_home(&h.config, &SecretKey::from_seed([89; 32]).public_key())
            .is_err()
    );
    h.db().execute("DELETE FROM private_home", []).unwrap();
    assert!(open(&other).with_device_control().is_err());
    Broker::check_private_home(&h.config, &pin).unwrap();
    open(&h.config).with_device_control().unwrap();
    assert_eq!(h.read::<u32>("SELECT count(*) FROM private_home"), 1);
}

#[test]
fn control_is_optional_and_registration_is_owned_scoped_and_terminal() {
    let h = guild(0);
    let p = pairing(&h, 1, 1, 34);
    assert!(send(&h, &h.broker, &h.alice, confirm(&p)).is_err());
    let b = open(&h.config).with_device_control().unwrap();
    let alice = |cmd| send(&h, &b, &h.alice, cmd);
    let eve = |cmd| send(&h, &b, &h.members[0], cmd);
    assert!(eve(confirm(&p)).is_err());
    for seed in [1, 2, 10, 11] {
        assert!(alice(confirm(&pairing(&h, 2, 1, seed))).is_err())
    }
    let mut wrong = OwnerRequest {
        version: 1,
        broker_key: "wrong".into(),
        command: confirm(&p),
    };
    assert!(
        b.owner_control(&h.alice.id(), &signed(t0()), &wrong, t0())
            .is_err()
    );
    wrong.broker_key = pin(&h);
    let late = t0() + Duration::seconds(900);
    assert!(
        b.owner_control(&h.alice.id(), &signed(late), &wrong, late)
            .is_err()
    );
    let booked = alice(confirm(&p)).unwrap();
    assert_eq!(booked, alice(confirm(&p)).unwrap());
    assert!(alice(confirm(&pairing(&h, 1, 1, 35))).is_err());
    assert_eq!(
        eve(Command::List).unwrap(),
        Response::Inventory { devices: vec![] }
    );
    assert!(eve(revoke(&p)).is_err() && eve(stop(1, Some(&p))).is_err());
    assert!(
        b.add_member(
            Identity::new("github:other", home::HOME, &p.device_key),
            t0()
        )
        .is_err()
    );
    let next = pairing(&h, 1, 2, 40);
    assert!(alice(confirm(&next)).is_err());
    let revoked = alice(revoke(&p)).unwrap();
    assert_ne!(revoked, booked);
    assert_eq!(revoked, alice(confirm(&p)).unwrap());
    assert!(alice(confirm(&pairing(&h, 1, 3, 41))).is_err());
    assert!(alice(confirm(&pairing(&h, 1, 2, 34))).is_err());
    alice(confirm(&next)).unwrap();
    assert_eq!(revoked, alice(revoke(&p)).unwrap());
    let Response::Inventory { devices } = alice(Command::List).unwrap() else {
        panic!()
    };
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].target, next.target);
    assert!(devices[0].revoked_at.is_none());
    assert_eq!(h.read::<u32>("SELECT COUNT(*) FROM members"), 5);
    assert_eq!(h.read::<u32>("SELECT COUNT(*) FROM owner_devices"), 2);
}

#[test]
fn a_copy_after_an_outage_cannot_move_a_stop_to_a_new_generation() {
    let h = guild(0);
    let b = open(&h.config).with_device_control().unwrap();
    let run = |cmd| send(&h, &b, &h.alice, cmd).unwrap();
    let [a, c] = [1, 2].map(|id| pairing(&h, id, 1, id + 40));
    run(confirm(&a));
    run(confirm(&c));
    let original = OwnerRequest {
        version: 1,
        broker_key: pin(&h),
        command: stop(1, None),
    };
    let q = signed(t0());
    let first = b.owner_control(&h.alice.id(), &q, &original, t0()).unwrap();
    assert_eq!(
        b.owner_control(&h.alice.id(), &q, &original, t0()).unwrap(),
        first
    );
    assert!(send(&h, &b, &h.alice, stop(1, Some(&a))).is_err());
    run(stop(2, Some(&a)));
    run(revoke(&c));
    run(confirm(&pairing(&h, 2, 2, 45)));
    run(confirm(&pairing(&h, 3, 1, 46)));
    let restarted = open(&h.config).with_device_control().unwrap();
    let cmd = Command::Progress {
        request_id: format!("{:032x}", 1),
    };
    assert!(send(&h, &restarted, &h.members[1], cmd.clone()).is_err());
    let saved = send(&h, &restarted, &h.alice, cmd).unwrap();
    assert_eq!(
        saved,
        send(&h, &restarted, &h.alice, stop(1, None)).unwrap()
    );
    let Response::Stop {
        targets, revision, ..
    } = saved
    else {
        panic!()
    };
    assert_eq!(revision, 1);
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].stop_revision, 2);
    assert_eq!(targets[1].stop_revision, 1);
    assert_eq!(targets[1].target, c.target);
    assert!(targets[1].revoked_at.is_some());
    assert!(
        targets
            .iter()
            .all(|d| d.closed_through == 0 && d.last_seen.is_none())
    );
    assert_eq!(h.read::<u32>("SELECT COUNT(*) FROM owner_stops"), 2);
}

#[test]
fn suspended_members_can_still_restrict_their_devices_and_denials_stay_denied() {
    let h = guild(0);
    let b = open(&h.config).with_device_control().unwrap();
    let a = pairing(&h, 1, 1, 63);
    send(&h, &b, &h.alice, confirm(&a)).unwrap();
    let req = OwnerRequest {
        version: 1,
        broker_key: pin(&h),
        command: confirm(&pairing(&h, 2, 1, 64)),
    };
    let call = |q| b.owner_control(&h.alice.id(), &q, &req, t0());
    let toggle = |v: bool| {
        h.db()
            .execute("UPDATE members SET suspended=?1", [v])
            .unwrap()
    };
    toggle(true);
    let q = signed(t0());
    assert!(call(q.clone()).is_err());
    send(&h, &b, &h.alice, stop(3, None)).unwrap();
    send(&h, &b, &h.alice, revoke(&a)).unwrap();
    toggle(false);
    assert!(call(q).is_err());
    call(signed(t0())).unwrap();
}

#[test]
fn the_limit_is_per_owner_and_rotating_keys_preserves_a_slot() {
    let h = guild(0);
    let b = open(&h.config).with_device_control().unwrap();
    let run = |cmd| send(&h, &b, &h.alice, cmd);
    for n in 1..=MAX_DEVICES as u8 {
        run(confirm(&pairing(&h, n, 1, n + 64))).unwrap();
    }
    let extra = pairing(&h, 100, 1, 151);
    assert!(run(confirm(&extra)).is_err());
    run(revoke(&pairing(&h, 1, 1, 65))).unwrap();
    assert!(run(confirm(&extra)).is_err());
    run(confirm(&pairing(&h, 1, 2, 153))).unwrap();
    let other = &h.members[0];
    let doc = Pairing::issue(
        &other.id(),
        &pin(&h),
        extra.target,
        &extra.request_id,
        &SecretKey::from_seed([151; 32]),
        t0().timestamp(),
    )
    .unwrap();
    send(&h, &b, other, confirm(&doc)).unwrap();
}

#[test]
#[ignore = "measure inventory and stop queries against a fully open 10000-shard job"]
fn measure_control_on_a_busy_broker() {
    let h = home::guild_with(0, |c| c.policy.overdraft_limit_ncu = -100_000.0);
    h.submit(&home::manifest("busy", 10_000));
    let open_shards = || h.read::<u32>("SELECT COUNT(*) FROM shards WHERE phase='primary'");
    assert_eq!(open_shards(), 10_000);
    let b = open(&h.config).with_device_control().unwrap();
    let run = |cmd| send(&h, &b, &h.alice, cmd).unwrap();
    let start = std::time::Instant::now();
    for n in 1..=MAX_DEVICES as u8 {
        run(confirm(&pairing(&h, n, 1, n + 64)));
    }
    let paired = start.elapsed();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        let Response::Inventory { devices } = run(Command::List) else {
            panic!()
        };
        assert_eq!(devices.len(), MAX_DEVICES);
    }
    let listed = start.elapsed();
    let start = std::time::Instant::now();
    for id in 1..=10 {
        let Response::Stop { targets, .. } = run(stop(id, None)) else {
            panic!()
        };
        assert_eq!(targets.len(), MAX_DEVICES);
    }
    eprintln!(
        "64 registrations {paired:?}, 100 inventories {listed:?}, 10 full stops {:?}",
        start.elapsed()
    );
    assert_eq!(open_shards(), 10_000);
}
