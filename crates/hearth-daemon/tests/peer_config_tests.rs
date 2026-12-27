//! What the operators allow across one peering (RFC-0008 §3).

mod book;
mod home;
mod relay;
mod wire;

use std::sync::Arc;

use chrono::Utc;
use hearth_core::WorkloadPrimitive::{DataSynth, EvalShard};
use hearth_daemon::{GuildConfig, PeerBroker};
use home::*;

fn configured(config: &GuildConfig, settings: &str) -> GuildConfig {
    let peer = &config.peers[0];
    let file = config.data_dir.join("borrow.toml");
    std::fs::write(
        &file,
        format!(
            r#"
domain = "{AWAY}"
data_dir = "."
approved_runtimes = ["{CUDA}"]
[[peers]]
domain = "{HOME}"
public_key = "{}"
broker = "{}"
{settings}
"#,
            peer.public_key,
            peer.broker.as_deref().unwrap()
        ),
    )
    .unwrap();
    GuildConfig::load(&file).unwrap()
}

#[tokio::test]
async fn each_operator_can_limit_the_kinds_of_work() {
    for (lender, borrower, offered, allowed) in [
        (DataSynth, DataSynth, vec![], true),
        (DataSynth, DataSynth, vec![DataSynth, EvalShard], true),
        (DataSynth, DataSynth, vec![EvalShard], false),
        (DataSynth, EvalShard, vec![], false),
        (EvalShard, DataSynth, vec![], false),
    ] {
        let mut home = guild_with(4, |config| config.peers[0].primitives = [lender].into());
        let config = relay::connect(&mut home).await;
        let config = configured(&config, &format!("primitives = [\"{borrower}\"]"));
        home.stay_awake(Utc::now());
        let id = home.submit(&manifest("work", 1));
        let peer = PeerBroker::new(&config, HOME).unwrap();
        assert_eq!(peer.open_jobs().await.unwrap().len(), 1);
        // Check before asking for a lease. Returning it would count as a failed attempt.
        let preview = peer.job(&id).await;
        assert_eq!(preview.is_ok(), borrower == DataSynth);
        let broker = Arc::new(open(&config).with_peer_limit(HOME, 1.0).unwrap());
        let mut ask = offer();
        ask.primitives = offered;
        let lease = broker
            .lease_for_member(bob().id(), signed(Utc::now()), ask)
            .await
            .unwrap();
        assert_eq!(lease.is_some(), allowed, "{lender} {borrower}");
        assert_eq!(
            home.broker.peer_status(AWAY).unwrap().open_shards,
            u32::from(allowed)
        );
    }
}

#[tokio::test]
async fn narrowing_the_list_does_not_cancel_an_existing_lease() {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    let first = open(&config);
    let held = book::lease(1, 1.0);
    first
        .hold_foreign_lease(HOME, &bob().id(), &held, 2.0)
        .unwrap();
    let strict = open(&configured(&config, "primitives = [\"eval.shard\"]"));
    let fresh = book::lease(2, 1.0);
    let hold = strict.hold_foreign_lease(HOME, &bob().id(), &fresh, 2.0);
    assert!(hold.unwrap_err().to_string().contains("primitive"));
    let done = receipt(&bob(), &held, "work", &[]);
    strict.record_delivery(HOME, &done, t0()).unwrap();
    assert_eq!(strict.peer_credit(HOME).unwrap().delivered_ncu, 1.0);
}
