use super::*;
mod approval;
mod barrier;
mod binding;
mod capacity;
mod chain;
mod grant;
mod handback;
mod lifecycle;
mod manifest;
mod mixed;
mod plan;
mod policy;
mod poll;
mod preview;
mod results;
mod roster;
mod started;
mod tally;
mod task;
mod trial;
mod view;
mod writing;
use hearth_core::SecretKey;
use serde_json::Value;
const START: i64 = 1_700_000_000_000;

fn key(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}
fn token(n: u8) -> String {
    format!("{n:02x}").repeat(16)
}
fn hash(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}
fn owner() -> Account {
    Account {
        guild: Guild {
            domain: "home.example".into(),
            key: key(1).public_key(),
        },
        member: "github:alice@home.example".into(),
        key: key(2).public_key(),
    }
}
fn offer(n: u8) -> Offer {
    Offer {
        owner: owner(),
        device: Device {
            target: Target {
                id: token(n + 4),
                generation: 1,
            },
            pairing: hash(n + 5),
            execution: key(n + 3).public_key(),
        },
        instance: token(n + 6),
        local_barrier: 1,
        stop_revision: 2,
        consent_revision: 3,
        policy: hash(n + 7),
        id: token(n + 8),
        issued: START,
        expires: START + 900_000,
    }
}
fn order(offers: &[Signed<Offer>]) -> Order {
    Order {
        provider: owner(),
        requester: owner(),
        job: token(10),
        manifest: hash(11),
        role: Role::Generate,
        runtime: OrderRuntime::Single(format!("hearth/mlx-lm@sha256:{}", hash(12))),
        limit: 1,
        generation: 1,
        id: token(13),
        issued: START + 10,
        expires: START + 800_000,
        offers: offers.iter().map(|s| s.body.reference()).collect(),
    }
}
fn check<T: Statement + Clone + std::fmt::Debug + PartialEq>(
    vectors: &Value,
    name: &str,
    doc: &Signed<T>,
    signer: u8,
) {
    assert!(doc.body.valid());
    assert_eq!(vectors[name]["reference"], doc.body.reference());
    assert_eq!(vectors[name]["signature"], doc.signature);
    let mut raw = serde_json::to_vec(doc).unwrap();
    let k = key(signer).public_key();
    assert_eq!(read::<T>(&raw, &k).as_ref(), Some(doc));
    assert!(read::<T>(&raw, &key(99).public_key()).is_none());
    raw.resize(crate::document::LIMIT, b' ');
    assert_eq!(read::<T>(&raw, &k).as_ref(), Some(doc));
    raw.push(b' ');
    assert!(read::<T>(&raw, &k).is_none());
    let mut version = doc.clone();
    version.version = 2;
    assert!(read::<T>(&serde_json::to_vec(&version).unwrap(), &k).is_none());
    let text = serde_json::to_string(doc).unwrap();
    for field in ["version", "other"] {
        let changed = format!("{{\"{field}\":1,{}", &text[1..]);
        assert!(read::<T>(changed.as_bytes(), &k).is_none())
    }
}

#[test]
fn provider_vectors_use_distinct_roles_and_cover_the_device_set() {
    let vectors: Value = serde_json::from_str(include_str!("tests/provider.json")).unwrap();
    let offer = offer(0).sign(&key(3)).unwrap();
    check(&vectors, "offer", &offer, 3);
    let list = [offer.body.device.clone()];
    assert_eq!(
        vectors["scope"]["reference"],
        scope(&owner(), &list, &token(9)).unwrap()
    );
    let mut replacement = list.clone();
    replacement[0].target.generation += 1;
    assert_ne!(
        scope(&owner(), &list, &token(9)),
        scope(&owner(), &replacement, &token(9))
    );
    let offers = [offer];
    let approved = order(&offers).sign(&key(2)).unwrap();
    check(&vectors, "order", &approved, 2);
    assert!(approved.covers(&owner(), &offers));
    for n in [1, 3] {
        assert!(
            !order(&offers)
                .sign(&key(n))
                .unwrap()
                .covers(&owner(), &offers)
        );
    }
    let mut other = offers.clone();
    other[0].body.policy = hash(23);
    assert!(!approved.covers(&owner(), &other));
    other[0] = other[0].body.clone().sign(&key(3)).unwrap();
    assert!(!approved.covers(&owner(), &other));
}

#[test]
fn every_offer_must_be_ordered_distinct_and_approved_even_if_unselected() {
    let mut offers: Vec<_> = (0..32)
        .map(|n| offer(n).sign(&key(n + 3)).unwrap())
        .collect();
    let sign = |offers: &[Signed<Offer>]| order(offers).sign(&key(2)).unwrap();
    let covered = |offers: &[Signed<Offer>]| sign(offers).covers(&owner(), offers);
    let valid = sign(&offers);
    assert!(valid.covers(&owner(), &offers));
    let last = offers.pop().unwrap();
    assert!(!valid.covers(&owner(), &offers));
    assert!(covered(&offers));
    offers.push(last);
    offers.push(offer(32).sign(&key(35)).unwrap());
    assert!(!covered(&offers));
    offers.pop();
    offers.swap(0, 1);
    assert!(!covered(&offers));
    offers.swap(0, 1);
    offers[1] = offer(1).sign(&key(2)).unwrap();
    assert!(!covered(&offers));
    let mut duplicate = offer(1);
    duplicate.device.execution = offer(0).device.execution;
    offers[1] = duplicate.sign(&key(3)).unwrap();
    assert!(!covered(&offers));
    assert!(!covered(&[]));
}

#[test]
fn personal_authority_never_covers_a_legacy_trial_or_self_audit() {
    let offers = [offer(0).sign(&key(3)).unwrap()];
    let o = order(&offers);
    for denied in [
        Order {
            runtime: OrderRuntime::Single("owner-trial-fixed/v1".into()),
            ..o.clone()
        },
        Order {
            role: Role::Score,
            ..o.clone()
        },
        Order {
            limit: 2,
            ..o.clone()
        },
        Order {
            expires: START + 900_001,
            ..o.clone()
        },
        Order {
            issued: START - 1,
            ..o.clone()
        },
        Order {
            generation: 0,
            ..o.clone()
        },
    ] {
        assert!(!denied.sign(&key(2)).unwrap().covers(&owner(), &offers));
    }
    let mut audit = Order {
        role: Role::Score,
        ..o
    };
    audit.requester.member = "github:bob@home.example".into();
    audit.requester.key = key(100).public_key();
    assert!(
        audit
            .clone()
            .sign(&key(2))
            .unwrap()
            .covers(&owner(), &offers)
    );
    audit.requester.member = "github:ALICE@home.example".into();
    assert!(!audit.sign(&key(2)).unwrap().covers(&owner(), &offers));
}

#[test]
fn a_new_order_cannot_rewrite_the_device_set_in_the_signed_job() {
    let offers: Vec<_> = (0..32)
        .map(|n| offer(n).sign(&key(n + 3)).unwrap())
        .collect();
    let devices: Vec<_> = offers.iter().map(|o| o.body.device.clone()).collect();
    let salt = token(9);
    let before = scope(&owner(), &devices[..1], &salt).unwrap();
    let after = scope(&owner(), &devices, &salt).unwrap();
    let job = manifest::authorizes(&manifest::RAW.replace(&before, &after)).unwrap();
    let authorize = |job: &ApprovedJob, list: &[Signed<Offer>], salt: Option<&str>| {
        let mut fresh = order(list);
        fresh.job = job.id().to_owned();
        fresh.manifest = job.digest().to_owned();
        fresh
            .sign(&key(2))
            .unwrap()
            .approved_for(&owner(), job, list, salt)
    };
    assert!(authorize(&job, &offers, Some(&salt)));
    assert!(!authorize(&job, &offers[..31], Some(&salt)));
    assert!(!authorize(&job, &offers, None));
    assert!(!authorize(&job, &offers, Some(&token(8))));
    let single = manifest::approved();
    assert!(authorize(&single, &offers[..1], Some(&salt)));
    assert!(!authorize(&single, &offers, Some(&salt)));
    assert_ne!(single.id(), job.id());
}
