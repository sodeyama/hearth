//! Adversarial tests for cross-guild shard settlement.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeZone, Utc};
use hearth_core::{
    AuditMethod, FederationError, FederationRouter, Guild, Identity, PeeringAgreement, Score,
    SecretKey, ShardReceipt, ShardSettlement, ShardStatus, ShardVerifier, SignatureError,
    WorkloadPrimitive,
};

const HOME: &str = "guild.alpha.example";
const PEER: &str = "guild.beta.example";
const RUNTIME: &str = "runtime@sha256:pinned";
const QUOTE: f64 = 2.0;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 0, 0, 0).unwrap()
}

/// Every test identity signs with the key derived from its own seed.
fn key(seed: u8) -> SecretKey {
    SecretKey::from_seed([seed; 32])
}

fn requester() -> Identity {
    Identity::new("github:requester", HOME, key(1).public_key())
}

fn worker() -> Identity {
    Identity::new("github:worker", PEER, key(2).public_key())
}

fn auditor() -> Identity {
    Identity::new("github:auditor", HOME, key(3).public_key())
}

fn router() -> FederationRouter {
    let mut home = Guild::new(HOME);
    home.vouch_member(requester()).unwrap();
    home.vouch_member(auditor()).unwrap();
    home.peer_with(PEER, 0.80, 10.0);
    let mut peer = Guild::new(PEER);
    peer.vouch_member(worker()).unwrap();
    FederationRouter::new([home, peer], 0.25)
}

/// A receipt signed with whichever test key matches the worker's public key.
fn receipt(worker: Identity, output: &str) -> ShardReceipt {
    let signer = (0..=u8::MAX)
        .map(key)
        .find(|key| key.public_key() == worker.public_key)
        .expect("test identities use seeded keys");
    ShardReceipt {
        lease_id: format!("lease-{}", worker.handle),
        job_id: "job-1".to_string(),
        shard_index: 0,
        worker,
        runtime: RUNTIME.to_string(),
        output_sha256: output.to_string(),
        metrics: BTreeMap::new(),
        scores: vec![],
        signature: String::new(),
    }
    .signed(&signer)
}

fn verifier() -> ShardVerifier {
    ShardVerifier::new(vec![RUNTIME.to_string()], AuditMethod::Rerun)
}

fn settle(
    router: &mut FederationRouter,
    primary: &ShardReceipt,
    audit: Option<&ShardReceipt>,
) -> Result<ShardStatus, FederationError> {
    settle_as(router, &requester().canonical_id(), QUOTE, primary, audit)
}

fn settle_as(
    router: &mut FederationRouter,
    requester_id: &str,
    quoted_ncu: f64,
    primary: &ShardReceipt,
    audit: Option<&ShardReceipt>,
) -> Result<ShardStatus, FederationError> {
    router.settle_shard(
        ShardSettlement {
            requester_guild: HOME,
            requester_id,
            primitive: WorkloadPrimitive::EvalShard,
            quoted_ncu,
            primary,
            audit,
        },
        &verifier(),
        now(),
    )
}

/// Balances and trust as `(requester, worker, trust)`.
fn state(router: &FederationRouter) -> (f64, f64, f64) {
    (
        router.guilds[HOME]
            .ledger
            .balance_of(&requester().canonical_id(), now()),
        router.guilds[PEER]
            .ledger
            .balance_of(&worker().canonical_id(), now()),
        router.guilds[HOME].peers[PEER].trust_score,
    )
}

const UNTOUCHED: (f64, f64, f64) = (0.0, 0.0, 0.80);

#[test]
fn independently_audited_shard_pays_the_worker() {
    let mut router = router();
    let status = settle(
        &mut router,
        &receipt(worker(), "a"),
        Some(&receipt(auditor(), "a")),
    );
    assert_eq!(status.unwrap(), ShardStatus::Verified);
    assert_eq!(state(&router), (-2.0, 2.0, 0.81));
}

#[test]
fn guilds_refuse_to_vouch_for_handles_that_say_nothing_or_mislead() {
    let vouch = |handle: &str| {
        Guild::new(HOME).vouch_member(Identity::new(handle, HOME, key(9).public_key()))
    };
    let longest = format!("github:{}", "a".repeat(249));
    for handle in [
        "github:a-b_c",
        "orcid:0000-0002-1825-0097",
        "domain:lab.example/a.b",
        &longest,
    ] {
        assert!(vouch(handle).is_ok(), "{handle}");
    }
    for handle in [
        "",
        "anon-99",
        "github:",
        "GitHub:alice",
        " github:alice",
        // These look like Alice in a list of members.
        "github:alice ",
        "github:alice\n",
        "github:alice\u{200b}",
        "github:\u{430}lice",
        "github:bob\r\u{1b}[2Kgithub:alice",
        // This looks like a member of another Guild.
        "github:alice@guild.b",
        // Operators paste handles into a shell.
        "github:$(reboot)",
        "github:alice;reboot",
        &format!("{longest}a"),
    ] {
        let err = vouch(handle).unwrap_err();
        assert!(matches!(err, FederationError::UnverifiableHandle(_)));
        // Whoever reads the message sees what is wrong.
        assert!(!err.to_string().contains(char::is_control), "{err}");
    }
}

#[test]
fn rejects_unvouched_participants() {
    let mut router = router();

    let stranger = Identity::new("github:stranger", PEER, key(9).public_key());
    let err = settle(&mut router, &receipt(stranger.clone(), "a"), None).unwrap_err();
    assert!(matches!(err, FederationError::NotVouched { .. }));

    // A known handle presenting a key its Guild never registered.
    let hijacked = Identity::new("github:worker", PEER, key(9).public_key());
    let err = settle(&mut router, &receipt(hijacked, "a"), None).unwrap_err();
    assert!(matches!(err, FederationError::NotVouched { .. }));

    let err = settle(
        &mut router,
        &receipt(worker(), "a"),
        Some(&receipt(stranger, "a")),
    )
    .unwrap_err();
    assert!(matches!(err, FederationError::NotVouched { .. }));

    let nobody = "github:nobody@guild.alpha.example";
    let err = settle_as(&mut router, nobody, QUOTE, &receipt(worker(), "a"), None).unwrap_err();
    assert!(matches!(err, FederationError::NotVouched { .. }));

    assert_eq!(state(&router), UNTOUCHED);
}

#[test]
fn guilds_refuse_unusable_keys() {
    // Another spelling of a key would look like another key.
    let shouted = key(1).public_key().to_uppercase();
    let shouted = shouted.replace("ED25519", "ed25519");
    for bad in ["", "ed25519:req01", &shouted] {
        let err = Guild::new(HOME)
            .vouch_member(Identity::new("github:x", HOME, bad))
            .unwrap_err();
        assert!(matches!(err, FederationError::InvalidPublicKey { .. }));
    }
}

#[test]
fn rejects_receipts_that_were_altered_or_signed_by_someone_else() {
    let mut router = router();
    let genuine = receipt(worker(), "a");

    let altered = ShardReceipt {
        output_sha256: "b".to_string(),
        ..genuine.clone()
    };
    let forged = genuine.clone().signed(&key(9));
    let scored = ShardReceipt {
        scores: vec![Score::from([-1.0, 0.0])],
        ..genuine.clone()
    };
    let rescored = ShardReceipt {
        scores: vec![Score::from([-1.0, 9.0])],
        ..scored.clone().signed(&key(2))
    };
    let unsigned = ShardReceipt {
        signature: String::new(),
        ..genuine.clone()
    };
    for (bad, expected) in [
        (altered, SignatureError::Mismatch),
        (forged, SignatureError::Mismatch),
        (scored, SignatureError::Mismatch),
        (rescored, SignatureError::Mismatch),
        (unsigned, SignatureError::MalformedSignature),
    ] {
        let err = settle(&mut router, &bad, None).unwrap_err();
        assert!(
            matches!(err, FederationError::InvalidSignature { reason, .. } if reason == expected)
        );
    }

    // A forged audit must not be able to slash an honest worker.
    let forged_audit = receipt(auditor(), "b").signed(&key(9));
    let err = settle(&mut router, &genuine, Some(&forged_audit)).unwrap_err();
    assert!(matches!(err, FederationError::InvalidSignature { .. }));
    assert_eq!(state(&router), UNTOUCHED);
}

#[test]
fn rejects_audits_that_prove_nothing() {
    let mut router = router();
    let primary = receipt(worker(), "a");

    let err = settle(&mut router, &primary, Some(&primary)).unwrap_err();
    assert!(matches!(err, FederationError::SelfAudit(_)));

    // The same person, vouched by a second Guild under a different key or name.
    for (handle, seed) in [
        ("github:worker", 8),
        ("github:Worker", 8),
        ("github:alias", 2),
    ] {
        let alias = Identity::new(handle, HOME, key(seed).public_key());
        let home = router.guilds.get_mut(HOME).unwrap();
        home.vouch_member(alias.clone()).unwrap();
        let err = settle(&mut router, &primary, Some(&receipt(alias, "a"))).unwrap_err();
        assert!(matches!(err, FederationError::SelfAudit(_)));
    }

    let other_shard = ShardReceipt {
        shard_index: 7,
        ..receipt(auditor(), "a")
    }
    .signed(&key(3));
    let err = settle(&mut router, &primary, Some(&other_shard)).unwrap_err();
    assert!(matches!(err, FederationError::AuditShardMismatch));

    let other_runtime = ShardReceipt {
        runtime: "undeclared@sha256:pinned".to_string(),
        ..receipt(auditor(), "a")
    }
    .signed(&key(3));
    let err = settle(&mut router, &primary, Some(&other_runtime)).unwrap_err();
    assert!(matches!(err, FederationError::InadmissibleAudit(_)));

    assert_eq!(state(&router), UNTOUCHED);
}

#[test]
fn enforces_the_peering_agreement() {
    let primary = receipt(worker(), "a");

    let mut unpeered = router();
    unpeered.guilds.get_mut(HOME).unwrap().peers.clear();
    let err = settle(&mut unpeered, &primary, None).unwrap_err();
    assert!(matches!(err, FederationError::NotPeered { .. }));

    let mut suspended = router();
    peering(&mut suspended).trust_score = 0.39;
    let err = settle(&mut suspended, &primary, None).unwrap_err();
    assert!(matches!(err, FederationError::PeeringRefused { .. }));

    let mut disallowed = router();
    peering(&mut disallowed)
        .allowed_primitives
        .remove(&WorkloadPrimitive::EvalShard);
    let err = settle(&mut disallowed, &primary, None).unwrap_err();
    assert!(matches!(err, FederationError::PeeringRefused { .. }));
    assert_eq!(state(&disallowed), UNTOUCHED);
}

#[test]
fn enforces_the_bilateral_credit_limit() {
    let mut router = router();
    let requester = requester().canonical_id();
    let primary = receipt(worker(), "a");
    let err = settle_as(&mut router, &requester, 10.5, &primary, None).unwrap_err();
    assert!(matches!(
        err,
        FederationError::BilateralLimitExceeded { .. }
    ));
    assert_eq!(state(&router), UNTOUCHED);

    // A full credit line must not shield a forged shard from slashing.
    let audit = receipt(auditor(), "b");
    let status = settle_as(&mut router, &requester, 10.5, &primary, Some(&audit));
    assert_eq!(status.unwrap(), ShardStatus::Disputed);
    assert_eq!(state(&router), (0.0, 0.0, 0.55));
}

#[test]
fn a_shard_pays_out_only_once() {
    let mut router = router();
    let primary = receipt(worker(), "a");
    settle(&mut router, &primary, None).unwrap();
    let paid = state(&router);

    let err = settle(&mut router, &primary, None).unwrap_err();
    assert!(matches!(err, FederationError::ShardAlreadySettled { .. }));
    let err = settle(&mut router, &receipt(auditor(), "a"), None).unwrap_err();
    assert!(matches!(err, FederationError::ShardAlreadySettled { .. }));
    assert_eq!(state(&router), paid);
}

#[test]
fn a_failed_receipt_is_slashed_once_and_the_shard_stays_open() {
    let mut router = router();
    let forged = receipt(worker(), "forged");
    let audit = receipt(auditor(), "a");
    let status = settle(&mut router, &forged, Some(&audit)).unwrap();
    assert_eq!(status, ShardStatus::Disputed);

    // Replaying without the audit must not turn the failure into a payout.
    let err = settle(&mut router, &forged, None).unwrap_err();
    assert!(matches!(
        err,
        FederationError::ReceiptAlreadyRejected { .. }
    ));
    assert_eq!(state(&router), (0.0, 0.0, 0.55));

    // Another worker can still complete the shard.
    let status = settle(&mut router, &audit, None).unwrap();
    assert_eq!(status, ShardStatus::Verified);
}

#[test]
fn a_shard_refused_for_lack_of_credit_can_be_retried() {
    let mut router = router();
    peering(&mut router).net_ncu_flow = 9.0;
    let primary = receipt(worker(), "a");
    assert!(settle(&mut router, &primary, None).is_err());

    peering(&mut router).net_ncu_flow = 0.0;
    let status = settle(&mut router, &primary, None).unwrap();
    assert_eq!(status, ShardStatus::Verified);
}

#[test]
fn shards_within_a_guild_need_no_peering() {
    let mut router = router();
    let status = settle(&mut router, &receipt(auditor(), "a"), None);
    assert_eq!(status.unwrap(), ShardStatus::Verified);
}

fn peering(router: &mut FederationRouter) -> &mut PeeringAgreement {
    router
        .guilds
        .get_mut(HOME)
        .unwrap()
        .peers
        .get_mut(PEER)
        .unwrap()
}
