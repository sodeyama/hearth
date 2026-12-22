//! Adversarial tests for cross-guild shard settlement.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeZone, Utc};
use hearth_core::{
    ExactDigestVerifier, FederationError, FederationRouter, Guild, Identity, PeeringAgreement,
    ShardReceipt, ShardSettlement, ShardStatus, WorkloadPrimitive,
};

const HOME: &str = "guild.alpha.example";
const PEER: &str = "guild.beta.example";
const RUNTIME: &str = "runtime@sha256:pinned";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 0, 0, 0).unwrap()
}

fn requester() -> Identity {
    Identity::new("github:requester", HOME, "ed25519:req")
}

fn worker() -> Identity {
    Identity::new("github:worker", PEER, "ed25519:wrk")
}

fn auditor() -> Identity {
    Identity::new("github:auditor", HOME, "ed25519:aud")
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

fn receipt(worker: Identity, output: &str) -> ShardReceipt {
    ShardReceipt {
        job_id: "job-1".to_string(),
        shard_index: 0,
        worker,
        output_sha256: output.to_string(),
        ncu_claimed: 2.0,
        runtime_digest: RUNTIME.to_string(),
        signature: "unverified".to_string(),
        metrics: BTreeMap::new(),
    }
}

fn settle(
    router: &mut FederationRouter,
    primary: &ShardReceipt,
    audit: Option<&ShardReceipt>,
) -> Result<ShardStatus, FederationError> {
    router.settle_shard(
        ShardSettlement {
            requester_guild: HOME,
            requester_id: &requester().canonical_id(),
            primitive: WorkloadPrimitive::EvalShard,
            primary,
            audit,
        },
        &ExactDigestVerifier::new(RUNTIME),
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
fn guilds_refuse_to_vouch_for_anonymous_handles() {
    let err = Guild::new(HOME)
        .vouch_member(Identity::new("anon-99", HOME, "ed25519:x"))
        .unwrap_err();
    assert!(matches!(err, FederationError::UnverifiableHandle(_)));
}

#[test]
fn rejects_unvouched_participants() {
    let mut router = router();

    let stranger = Identity::new("github:stranger", PEER, "ed25519:zzz");
    let err = settle(&mut router, &receipt(stranger.clone(), "a"), None).unwrap_err();
    assert!(matches!(err, FederationError::NotVouched { .. }));

    // A known handle presenting a key its Guild never registered.
    let hijacked = Identity::new("github:worker", PEER, "ed25519:zzz");
    let err = settle(&mut router, &receipt(hijacked, "a"), None).unwrap_err();
    assert!(matches!(err, FederationError::NotVouched { .. }));

    let err = settle(
        &mut router,
        &receipt(worker(), "a"),
        Some(&receipt(stranger, "a")),
    )
    .unwrap_err();
    assert!(matches!(err, FederationError::NotVouched { .. }));

    let err = router
        .settle_shard(
            ShardSettlement {
                requester_guild: HOME,
                requester_id: "github:nobody@guild.alpha.example",
                primitive: WorkloadPrimitive::EvalShard,
                primary: &receipt(worker(), "a"),
                audit: None,
            },
            &ExactDigestVerifier::new(RUNTIME),
            now(),
        )
        .unwrap_err();
    assert!(matches!(err, FederationError::NotVouched { .. }));

    assert_eq!(state(&router), UNTOUCHED);
}

#[test]
fn rejects_audits_that_prove_nothing() {
    let mut router = router();
    let primary = receipt(worker(), "a");

    let err = settle(&mut router, &primary, Some(&primary)).unwrap_err();
    assert!(matches!(err, FederationError::SelfAudit(_)));

    // The same person, vouched by a second Guild under a different key.
    let alias = Identity::new("github:worker", HOME, "ed25519:alt");
    router
        .guilds
        .get_mut(HOME)
        .unwrap()
        .vouch_member(alias.clone())
        .unwrap();
    let err = settle(&mut router, &primary, Some(&receipt(alias, "a"))).unwrap_err();
    assert!(matches!(err, FederationError::SelfAudit(_)));

    let other_shard = ShardReceipt {
        shard_index: 7,
        ..receipt(auditor(), "a")
    };
    let err = settle(&mut router, &primary, Some(&other_shard)).unwrap_err();
    assert!(matches!(err, FederationError::AuditShardMismatch));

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
    let oversized = ShardReceipt {
        ncu_claimed: 10.5,
        ..receipt(worker(), "a")
    };
    let err = settle(&mut router, &oversized, None).unwrap_err();
    assert!(matches!(
        err,
        FederationError::BilateralLimitExceeded { .. }
    ));
    assert_eq!(state(&router), UNTOUCHED);

    // An oversized claim must not shield a forged shard from slashing.
    let status = settle(&mut router, &oversized, Some(&receipt(auditor(), "b")));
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
