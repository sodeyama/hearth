use super::wire::{Authority, id};
use crate::{
    Broker, GuildConfig, SignedRequest, create_missing_broker_key,
    store::{self, devices},
};
use chrono::{DateTime, Utc};
use hearth_client::{
    auth::{request_payload, sha256_hex},
    device::{Command, Device, OwnerRequest, Pairing, Response, Target},
};
use hearth_core::{Identity, SecretKey, SigningPayload, Standing, verify_signature};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

pub const START: i64 = 1_800_000_000;
pub fn instant(at: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(at, 0).unwrap()
}

fn message(pin: &Authority, cmd: Command, at: i64) -> (OwnerRequest, SigningPayload) {
    let request = OwnerRequest {
        version: 1,
        broker_key: pin.controller.clone(),
        command: cmd,
    };
    let body = serde_json::to_vec(&request).unwrap();
    let payload = request_payload(
        &pin.guild,
        &pin.owner,
        "POST",
        "/v1/devices/owner?nonce=0123456789abcdef",
        instant(at).timestamp_millis(),
        &body,
    );
    (request, payload)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Witness {
    pub pin: Authority,
    pub pairing: Pairing,
    pub approval: String,
    pub enrolled: i64,
}

impl Witness {
    pub fn authentic(&self) -> bool {
        let p = &self.pairing;
        if !p.authentic()
            || !p.current(self.enrolled)
            || p.owner != self.pin.owner
            || p.guild != self.pin.guild
            || p.broker_key != self.pin.controller
            || DateTime::from_timestamp(self.enrolled, 0).is_none()
        {
            return false;
        }
        let (_, bytes) = message(
            &self.pin,
            Command::Confirm {
                pairing: Box::new(p.clone()),
            },
            self.enrolled,
        );
        verify_signature(&self.pin.member, &bytes, &self.approval).is_ok()
    }
    pub fn admitted(&self, db: &Connection, pin: &Authority) -> Option<Device> {
        if &self.pin != pin || !self.authentic() {
            return None;
        }
        let p = &self.pairing;
        let member = store::member(db, &pin.owner).ok()??;
        if member.account.suspended
            || member.standing() == Standing::Stopped
            || member.identity.public_key != pin.member
            || member.identity.canonical_id() != pin.owner
        {
            return None;
        }
        let row = devices::specific(db, &pin.owner, &p.target).ok()??;
        let proof:String=db.query_row("SELECT proof FROM owner_devices WHERE id=?1 AND generation=?2 AND owner=?3 AND device_key=?4",
            params![p.target.id,p.target.generation,p.owner,p.device_key],|r|r.get(0)).ok()?;
        (row.revoked_at.is_none()
            && row.registered_at == self.enrolled
            && row.fingerprint == p.fingerprint()
            && &serde_json::from_str::<Pairing>(&proof).ok()? == p)
            .then_some(row)
    }
}

pub struct Lab {
    pub broker: Broker,
    pub pin: Authority,
    pub member: SecretKey,
    _root: tempfile::TempDir,
}

impl Lab {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("guild.toml");
        let peer = SecretKey::from_seed([9; 32]).public_key();
        std::fs::write(&config,format!("domain='home.example'\ndata_dir='state'\napproved_runtimes=[]\n[[peers]]\ndomain='peer.example'\npublic_key='{peer}'\n")).unwrap();
        let mut config = GuildConfig::load(&config).unwrap();
        config.policy.max_leases_per_worker = 2;
        config
            .approved_runtimes
            .push(crate::RunnerKind::DryRun.reference());
        create_missing_broker_key(&config.data_dir).unwrap();
        let broker = Broker::open(config).unwrap().with_device_control().unwrap();
        let member = SecretKey::from_seed([1; 32]);
        let identity = Identity::new("github:owner", "home.example", member.public_key());
        let pin = Authority {
            guild: "home.example".into(),
            controller: broker.control_key.as_ref().unwrap().public_key(),
            owner: identity.canonical_id(),
            member: member.public_key(),
        };
        broker.add_member(identity, instant(START)).unwrap();
        let lab = Self {
            broker,
            pin,
            member,
            _root: dir,
        };
        lab.transact(super::timeline::install);
        lab.transact(super::pins::install);
        lab.snapshot();
        lab
    }

    pub fn transact<T>(&self, action: impl FnOnce(&Connection) -> T) -> T {
        self.broker.transact(|db| Ok(action(db))).unwrap()
    }

    pub fn control(&self, command: Command, at: i64) -> (Response, String) {
        let (body, payload) = message(&self.pin, command, at);
        let signature = self.member.sign(&payload);
        verify_signature(&self.pin.member, &payload, &signature).unwrap();
        let req = SignedRequest {
            signed_at: instant(at),
            sha256: sha256_hex(payload.as_bytes()),
        };
        let response = self
            .broker
            .owner_control(&self.pin.owner, &req, &body, instant(at))
            .unwrap();
        (response.data, signature)
    }

    pub fn enroll(&self, target: Target, key: &SecretKey, nonce: u32, at: i64) -> Witness {
        let pairing = Pairing::issue(
            &self.pin.owner,
            &self.pin.controller,
            target,
            &id(nonce),
            key,
            at,
        )
        .unwrap();
        let (response, approval) = self.control(
            Command::Confirm {
                pairing: Box::new(pairing.clone()),
            },
            at,
        );
        let Response::Registration { device } = response else {
            panic!()
        };
        let record = Witness {
            pin: self.pin.clone(),
            pairing,
            approval,
            enrolled: device.registered_at,
        };
        assert_eq!(
            self.transact(|db| record.admitted(db, &self.pin)),
            Some(device)
        );
        record
    }
}

#[test]
fn enrollment_needs_the_original_pairing_and_member_decision() {
    let lab = Lab::new();
    let target = Target {
        id: id(1),
        generation: 1,
    };
    let key = SecretKey::from_seed([2; 32]);
    let admitted = lab.enroll(target.clone(), &key, 8, START);
    let active = |proof: &Witness| lab.transact(|db| proof.admitted(db, &lab.pin).is_some());
    assert!(active(&admitted));
    let mut altered = admitted.clone();
    altered.pin.member = SecretKey::from_seed([3; 32]).public_key();
    assert!(!active(&altered));
    let mut late = admitted.clone();
    late.enrolled = late.pairing.expires;
    assert!(!late.authentic());
    let mut invented = admitted.clone();
    invented.pairing = Pairing::issue(
        &lab.pin.owner,
        &lab.pin.controller,
        Target {
            id: id(2),
            generation: 1,
        },
        &id(2),
        &key,
        START,
    )
    .unwrap();
    let (_, body) = message(
        &lab.pin,
        Command::Confirm {
            pairing: Box::new(invented.pairing.clone()),
        },
        START,
    );
    invented.approval = lab.member.sign(&body);
    assert!(invented.authentic());
    assert!(!active(&invented));
    lab.control(Command::Revoke { target }, START + 1);
    assert!(admitted.authentic());
    assert!(!active(&admitted));
}
