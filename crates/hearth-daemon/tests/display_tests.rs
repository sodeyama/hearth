mod home;
mod wire;
use chrono::{Duration, Utc};
use hearth_client::{
    control::Viewer,
    device::{Command, OwnerRequest, Pairing, Target},
    display::{Action, Fields, MAX_DISPLAYS, Manage, Observation, Phase, Proof, Read},
};
use hearth_core::{Identity, SecretKey};
use hearth_daemon::{broker_key, router};
use home::{HOME, Home, Node, guild, manifest, open, signed, t0};
use std::sync::Arc;
use tokio::net::TcpListener;
use wire::{Server, signed_at};

fn key(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}
fn pin(h: &Home) -> String {
    broker_key(&h.config.data_dir).unwrap().public_key()
}
fn proof(h: &Home, n: u8, at: i64) -> Proof {
    Proof::issue(&h.alice.id(), &pin(h), format!("{n:032x}"), &key(n), at).unwrap()
}
fn grant(p: &Proof, job: &str, fields: Fields, ttl_secs: u32) -> Manage {
    Manage {
        version: 1,
        broker_key: p.broker_key.clone(),
        action: Action::Grant {
            proof: Box::new(p.clone()),
            job: job.into(),
            alias: "trial".into(),
            fields,
            ttl_secs,
        },
    }
}
fn read(p: &Proof) -> Read {
    Read {
        version: 1,
        broker_key: p.broker_key.clone(),
        id: p.id.clone(),
    }
}

#[test]
fn projection_is_limited_to_an_owned_job_and_every_copy_rechecks_authority() {
    let h = guild(0);
    let first = h.submit(&manifest("first", 3));
    let second = h.submit_for(&h.members[1], &manifest("second", 1));
    let b = open(&h.config).with_device_control().unwrap();
    let p = proof(&h, 33, t0().timestamp());
    let cmd = grant(&p, &first, Fields::Counts, 6);
    let q = signed(t0());
    let owner = |n: &Node, c: &Manage| b.manage_display(&n.id(), &signed(t0()), c, t0());
    assert!(owner(&h.members[0], &cmd).is_err());
    assert!(owner(&h.alice, &grant(&p, &second, Fields::Both, 20)).is_err());
    let start = b
        .manage_display(&h.alice.id(), &q, &cmd, t0())
        .unwrap()
        .grants;
    let later = t0() + Duration::seconds(2);
    assert_eq!(
        start,
        b.manage_display(&h.alice.id(), &q, &cmd, later)
            .unwrap()
            .grants
    );
    for changed in [
        grant(&p, &first, Fields::Phase, 6),
        grant(&p, &first, Fields::Counts, 7),
        grant(&p, &second, Fields::Counts, 6),
    ] {
        assert!(owner(&h.alice, &changed).is_err());
    }
    let request = signed(t0());
    let active = b.read_display(&request, &read(&p), t0()).unwrap();
    assert!(active.phase.is_none());
    assert_eq!(active.counts.unwrap().open, 3);
    let wire = serde_json::to_string(&active).unwrap();
    for private in [
        HOME,
        "first",
        "second",
        "phase",
        "alice",
        "job",
        "device",
        "member",
        &first,
        &second,
        &p.viewer_key,
    ] {
        assert!(!wire.contains(private), "{private}");
    }
    let after_restart = open(&h.config).with_device_control().unwrap();
    let view = |n| after_restart.read_display(&request, &read(&p), t0() + Duration::seconds(n));
    assert!(view(5).is_ok());
    assert!(view(6).is_err());
    let suspend = |s: bool| {
        h.db()
            .execute("UPDATE members SET suspended=?1", [s])
            .unwrap()
    };
    suspend(true);
    assert!(view(4).is_err());
    suspend(false);
    assert!(view(4).is_ok());
    let list = Manage {
        version: 1,
        broker_key: pin(&h),
        action: Action::List,
    };
    assert_eq!(owner(&h.alice, &list).unwrap().grants.len(), 1);
    assert!(owner(&h.members[1], &list).unwrap().grants.is_empty());
    let revoke = Manage {
        version: 1,
        broker_key: pin(&h),
        action: Action::Revoke { id: p.id.clone() },
    };
    assert!(owner(&h.members[0], &revoke).is_err());
    for _ in 0..2 {
        assert!(
            owner(&h.alice, &revoke).unwrap().grants[0]
                .revoked
                .is_some()
        )
    }
    assert!(view(4).is_err());
    assert!(owner(&h.alice, &cmd).unwrap().grants[0].revoked.is_some());
    assert!(owner(&h.alice, &list).unwrap().grants.is_empty());
    assert_eq!(h.read::<u32>("SELECT COUNT(*) FROM display_grants"), 1);
}

#[test]
fn the_display_limit_and_key_namespace_survive_revocation() {
    let h = guild(0);
    let job = h.submit(&manifest("trial", 4));
    let b = open(&h.config).with_device_control().unwrap();
    let add = |p: &Proof| {
        b.manage_display(
            &h.alice.id(),
            &signed(t0()),
            &grant(p, &job, Fields::Both, 50),
            t0(),
        )
    };
    let doc = |n| proof(&h, n, t0().timestamp());
    for seed in [1, 2, 10, 11] {
        assert!(add(&doc(seed)).is_err())
    }
    assert!(add(&proof(&h, 120, t0().timestamp() - 900)).is_err());
    for seed in 50..50 + MAX_DISPLAYS as u8 {
        add(&doc(seed)).unwrap();
    }
    assert!(add(&doc(200)).is_err());
    let before = t0() - Duration::seconds(1);
    let list = Manage {
        version: 1,
        broker_key: pin(&h),
        action: Action::List,
    };
    let earlier = |r: &Manage| b.manage_display(&h.alice.id(), &signed(before), r, before);
    assert!(earlier(&list).unwrap().grants.is_empty());
    let extra = grant(&proof(&h, 201, before.timestamp()), &job, Fields::Both, 50);
    assert!(earlier(&extra).is_err());
    let p = doc(50);
    let denied = Manage {
        version: 1,
        broker_key: pin(&h),
        action: Action::Revoke { id: p.id.clone() },
    };
    b.manage_display(&h.alice.id(), &signed(t0()), &denied, t0())
        .unwrap();
    earlier(&extra).unwrap();
    assert_eq!(
        b.manage_display(&h.alice.id(), &signed(t0()), &list, t0())
            .unwrap()
            .grants
            .len(),
        MAX_DISPLAYS
    );
    assert!(
        b.add_member(Identity::new("github:other", HOME, &p.viewer_key), t0())
            .is_err()
    );
    let pairing = Pairing::issue(
        &h.alice.id(),
        &pin(&h),
        Target {
            id: "d".repeat(32),
            generation: 1,
        },
        &"e".repeat(32),
        &key(50),
        t0().timestamp(),
    )
    .unwrap();
    let enroll = OwnerRequest {
        version: 1,
        broker_key: pin(&h),
        command: Command::Confirm {
            pairing: Box::new(pairing),
        },
    };
    assert!(
        b.owner_control(&h.alice.id(), &signed(t0()), &enroll, t0())
            .is_err()
    );
}

#[test]
fn a_private_key_cannot_become_a_peer_when_control_is_switched_off() {
    let h = guild(0);
    let job = h.submit(&manifest("private", 2));
    let b = open(&h.config).with_device_control().unwrap();
    let view = proof(&h, 210, t0().timestamp());
    let display = |action| {
        b.manage_display(&h.alice.id(), &signed(t0()), &action, t0())
            .unwrap()
    };
    display(grant(&view, &job, Fields::Phase, 60));
    display(Manage {
        version: 1,
        broker_key: pin(&h),
        action: Action::Revoke { id: view.id },
    });
    let worker = Pairing::issue(
        &h.alice.id(),
        &pin(&h),
        Target {
            id: "a".repeat(32),
            generation: 1,
        },
        &"b".repeat(32),
        &key(211),
        t0().timestamp(),
    )
    .unwrap();
    let device = |command| {
        b.owner_control(
            &h.alice.id(),
            &signed(t0()),
            &OwnerRequest {
                version: 1,
                broker_key: pin(&h),
                command,
            },
            t0(),
        )
        .unwrap()
    };
    device(Command::Confirm {
        pairing: Box::new(worker.clone()),
    });
    device(Command::Revoke {
        target: worker.target,
    });
    for seed in [210, 211, 212] {
        let mut conf = h.config.clone();
        conf.peers[0].public_key = key(seed).public_key();
        assert_eq!(hearth_daemon::Broker::open(conf).is_ok(), seed == 212);
    }
}

#[tokio::test]
async fn a_real_viewer_gets_no_member_or_stop_authority() {
    let h = guild(0);
    let job = h.submit(&manifest("private-name", 2));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s = Server {
        address: listener.local_addr().unwrap(),
        key: pin(&h),
    };
    let b = open(&h.config).with_device_control().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(Arc::new(b))).await });
    let p = proof(&h, 88, Utc::now().timestamp() - 5);
    let manage = |op: &Manage| {
        signed_at(
            &h.alice.id(),
            &h.alice.key,
            "POST",
            "/v1/devices/display-owner?nonce=ab455612cd098187",
            &serde_json::to_vec(op).unwrap(),
            Utc::now(),
        )
    };
    let allow = manage(&grant(&p, &job, Fields::Phase, 100));
    s.send(&allow, 200, true).await;
    let caller = format!("display:{}", p.id);
    let sign = |route: &str, body: &[u8], k: &SecretKey| {
        signed_at(&caller, k, "POST", route, body, Utc::now())
    };
    let path = "/v1/devices/display?nonce=0123456789abcdef";
    for who in [caller.clone(), format!("display:{}", "b".repeat(32))] {
        let oversized = signed_at(
            &who,
            &key(87),
            "POST",
            path,
            &vec![b' '; 16 * 1024 + 1],
            Utc::now(),
        );
        s.send(&oversized, 413, false).await;
    }
    let bytes = serde_json::to_vec(&read(&p)).unwrap();
    let req = sign(path, &bytes, &key(88));
    let snapshot: Observation = serde_json::from_str(&s.send(&req, 200, true).await).unwrap();
    assert_eq!(snapshot.phase, Some(Phase::Open));
    assert!(snapshot.counts.is_none());
    s.send(&sign(path, &bytes, &key(87)), 401, false).await;
    let mut altered = read(&p);
    altered.id = "d".repeat(32);
    s.send(
        &sign(path, &serde_json::to_vec(&altered).unwrap(), &key(88)),
        401,
        false,
    )
    .await;
    for path in [
        "/v1/devices/owner?nonce=0123456789abcdef",
        "/v1/devices/display-owner?nonce=0123456789abcdef",
        "/v1/jobs",
        "/v1/leases",
    ] {
        s.send(&sign(path, b"{}", &key(88)), 401, false).await;
    }
    let url = format!("http://{}", s.address);
    let view = Viewer::new(&url, p.clone(), key(88)).unwrap();
    assert_eq!(view.read().await.unwrap().phase, Some(Phase::Open));
    let cancel = Manage {
        version: 1,
        broker_key: pin(&h),
        action: Action::Revoke { id: p.id.clone() },
    };
    s.send(&manage(&cancel), 200, true).await;
    s.send(&req, 403, true).await;
    s.send(&allow, 200, true).await;
    assert!(view.read().await.is_err());
}

#[test]
#[ignore = "measure grant reads over 10000 open shards"]
fn measure_views_on_busy_controller() {
    let h = home::guild_with(0, |c| c.policy.overdraft_limit_ncu = -100_000.0);
    let b = open(&h.config).with_device_control().unwrap();
    let job = h.submit(&manifest("trial", 10_000));
    let p = proof(&h, 52, t0().timestamp());
    b.manage_display(
        &h.alice.id(),
        &signed(t0()),
        &grant(&p, &job, Fields::Both, 300),
        t0(),
    )
    .unwrap();
    let started = std::time::Instant::now();
    for _ in 0..100 {
        let n = b
            .read_display(&signed(t0()), &read(&p), t0())
            .unwrap()
            .counts
            .unwrap();
        assert_eq!(n.open, 10_000);
    }
    eprintln!("100 display snapshots {:?}", started.elapsed());
}
