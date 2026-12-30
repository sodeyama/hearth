use super::*;
mod bridge;
mod control;
mod view;
use hearth_client::{
    capacity::{Audience, Challenge, Disclosure, Notice},
    document::Signed,
};
use std::time::{Duration, Instant};

struct Display {
    lab: Lab,
    host: Host,
    start: Instant,
    audience: Audience,
}

impl Display {
    fn new() -> Self {
        let lab = Lab::new();
        let (_, policies) = dispatch::pool(&lab, 1, 4);
        let host = policies[0].host.clone();
        let viewer = Account {
            guild: lab.owner.guild.clone(),
            member: "github:bob@home.example".into(),
            key: key(200).public_key(),
        };
        let identity = Identity::new("github:bob", "home.example", viewer.key.clone());
        lab.broker.add_member(identity, instant(BASE)).unwrap();
        Self {
            lab,
            host,
            audience: Audience {
                viewer,
                agreement: None,
            },
            start: Instant::now(),
        }
    }

    fn at(&self, ms: i64) -> Result<super::super::directory::Stamp> {
        self.lab
            .broker
            .capacity_clock
            .lock()
            .unwrap()
            .observe(BASE + ms, self.start + Duration::from_millis(ms as u64))
    }
    fn challenge(&self, to: &Audience, ms: i64) -> Result<Challenge> {
        let b = &self.lab.broker;
        b.transact(|db| {
            b.local_challenge(
                db,
                &self.lab.owner,
                &self.host.device.target,
                to,
                &self.at(ms)?,
            )
        })
    }
    fn note(&self, ms: i64) -> Notice {
        let c = self.challenge(&self.audience, ms).unwrap();
        assert!(c.matches(
            &self.lab.owner,
            &self.host.device.target,
            &self.audience,
            BASE + ms
        ));
        Notice {
            host: c.host,
            audience: c.audience,
            generation: c.generation,
            revision: c.revision,
            sequence: 1,
            observed_ms: c.issued_ms,
            expires_ms: c.issued_ms + 45000,
            disclosure: Some(Disclosure {
                label: "mac".into(),
                runtime: crate::MlxRuntime::reference(),
                memory_gib: None,
                free: true,
            }),
        }
    }
    fn update(&self, doc: &Signed<Notice>, ms: i64) -> Result<bool> {
        let b = &self.lab.broker;
        b.transact(|db| b.local_update(db, doc, &self.at(ms)?))
    }
    fn put(&self, n: &Notice, ms: i64) -> Result<bool> {
        self.update(&n.clone().sign(&key(2)).unwrap(), ms)
    }
    fn restart(&mut self) {
        self.lab.broker = Broker::open(self.lab.broker.config.clone())
            .unwrap()
            .with_device_control()
            .unwrap();
    }
}

#[test]
fn a_withdrawal_dominates_retries_and_new_generations_require_new_consent() {
    let mut d = Display::new();
    let old = d.note(200);
    let n = d.note(210);
    assert!(d.put(&old, 220).is_err());
    assert!(d.update(&n.clone().sign(&key(200)).unwrap(), 221).is_err());
    assert!(d.put(&n, 222).unwrap());
    assert!(!d.put(&n, 223).unwrap());
    let mut busy = n.clone();
    busy.disclosure.as_mut().unwrap().free = false;
    assert!(d.put(&busy, 224).is_err());
    busy.sequence += 1;
    busy.observed_ms += 15000;
    busy.expires_ms += 15000;
    let mut changed = busy.clone();
    changed.disclosure.as_mut().unwrap().memory_gib = Some(4);
    assert!(d.put(&changed, 15211).is_err());
    changed.revision += 1;
    assert!(d.put(&changed, 15211).is_err());
    assert!(d.put(&busy, 15212).unwrap());
    let mut withdraw = busy.clone();
    withdraw.sequence += 1;
    withdraw.disclosure = None;
    assert!(d.put(&withdraw, 15213).is_err());
    withdraw.revision += 1;
    assert!(d.put(&withdraw, 15214).unwrap());
    assert!(!d.put(&withdraw, 15215).unwrap());
    busy.revision = 3;
    busy.sequence += 2;
    assert!(d.put(&busy, 15216).is_err());
    d.restart();
    assert!(d.put(&busy, 15217).is_err());
    assert!(d.put(&n, 15218).is_err());
    let fresh = d.note(15300);
    assert_eq!(fresh.revision, 3);
    assert_ne!(fresh.generation, n.generation);
    assert!(d.put(&fresh, 15301).unwrap());
    d.restart();
    let mut refresh = fresh.clone();
    refresh.sequence += 1;
    assert!(d.put(&refresh, 15302).is_err());
    let challenge = d.note(15303);
    d.restart();
    assert!(d.put(&challenge, 15304).is_err());
    let fresh = d.note(15305);
    assert!(d.put(&fresh, 15306).unwrap());
}

#[test]
fn only_the_original_owner_and_binding_can_retire_a_generation_even_after_restart() {
    let mut d = Display::new();
    let mut n = d.note(201);
    assert!(d.put(&n, 202).unwrap());
    n.sequence = u32::MAX;
    assert!(d.put(&n, 203).is_err());
    d.restart();
    n.disclosure = None;
    n.revision += 1;
    n.observed_ms = BASE + 50000;
    n.expires_ms = n.observed_ms + 45000;
    let mut changed = n.clone();
    changed.host.owner = d.audience.viewer.clone();
    let forged = changed.sign(&key(200)).unwrap();
    assert!(forged.current(BASE + 50001));
    assert!(d.update(&forged, 50001).is_err());
    let mut swapped = n.clone();
    swapped.host.instance = id(241);
    assert!(d.put(&swapped, 50002).is_err());
    let mut jump = n.clone();
    jump.revision = u32::MAX;
    assert!(d.put(&jump, 50003).is_err());
    assert!(d.put(&n, 50004).unwrap());
    assert!(!d.put(&n, 50005).unwrap());
}

#[test]
fn an_owner_withdrawal_can_arrive_before_the_first_announcement() {
    let mut d = Display::new();
    let first = d.note(200);
    let mut end = first.clone();
    end.disclosure = None;
    end.sequence = 2;
    end.revision += 1;
    let mut wrong = end.clone();
    wrong.host.owner = d.audience.viewer.clone();
    assert!(d.update(&wrong.sign(&key(200)).unwrap(), 201).is_err());
    let mut wrong = end.clone();
    wrong.revision += 1;
    assert!(d.put(&wrong, 202).is_err());
    let mut wrong = end.clone();
    wrong.sequence = 1;
    assert!(d.put(&wrong, 203).is_err());
    assert!(d.put(&end, 204).unwrap());
    assert!(!d.put(&end, 205).unwrap());
    assert!(d.put(&first, 206).is_err());
    d.restart();
    assert!(!d.put(&end, 207).unwrap());
    assert!(d.put(&first, 208).is_err());
    let fresh = d.note(209);
    assert_eq!(fresh.revision, 3);
    assert!(d.put(&fresh, 210).unwrap());
    assert!(d.put(&end, 211).is_err());
}

#[test]
fn an_ordinary_refresh_leaves_pending_consent_usable_but_withdrawal_fences_both() {
    let d = Display::new();
    let mut active = d.note(210);
    assert!(d.put(&active, 211).unwrap());
    let mut second = d.note(220);
    second.disclosure.as_mut().unwrap().label = "new".into();
    active.sequence = 2;
    active.observed_ms += 15;
    assert!(d.put(&active, 225).unwrap());
    assert!(d.put(&second, 230).unwrap());
    let pending = d.note(240);
    let mut end = pending.clone();
    end.sequence = u32::MAX;
    end.disclosure = None;
    end.revision += 1;
    assert!(d.put(&end, 241).unwrap());
    second.sequence += 1;
    assert!(d.put(&second, 242).is_err());
    assert!(d.put(&pending, 243).is_err());
    let mut last = d.note(250);
    assert!(d.put(&last, 251).unwrap());
    let other = d.note(252);
    let mut refresh = last.clone();
    refresh.sequence = 2;
    refresh.observed_ms += 10;
    assert!(d.put(&refresh, 261).unwrap());
    last.sequence = u32::MAX;
    last.disclosure = None;
    last.revision += 1;
    assert!(d.put(&last, 262).unwrap());
    assert!(d.put(&other, 263).is_err());
}
