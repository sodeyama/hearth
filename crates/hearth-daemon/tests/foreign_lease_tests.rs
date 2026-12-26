//! A lease can be signed by the right broker and still be wrong.

mod home;
mod relay;
mod wire;

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use chrono::Utc;
use hearth_client::api::{Lease, MAX_OUTPUT_BYTES};
use hearth_core::WorkloadPrimitive;
use hearth_daemon::{ForeignJob, PeerBroker};
use home::*;

async fn job_and_lease() -> (ForeignJob, Lease) {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    let text = manifest("writing", 3);
    let id = home.submit(&text);
    let peer = PeerBroker::new(&config, HOME).unwrap();
    let job = peer.job(&id).await.unwrap();
    assert_eq!(job.signed, home.broker.signed_manifest(&id).unwrap());
    (job, home.lend(&bob(), t0()).unwrap())
}

#[tokio::test]
async fn the_whole_lease_must_follow_from_the_offer_and_the_manifest() {
    let (job, lease) = job_and_lease().await;
    let check = |lease: &Lease| job.check_lease(lease, &offer(), 1.0, t0());
    check(&lease).unwrap();
    let wrong = |change: fn(&mut Lease)| {
        let mut other = lease.clone();
        change(&mut other);
        assert!(check(&other).is_err(), "{other:?}");
    };
    wrong(|l| l.lease_id = "../another/lease".into());
    wrong(|l| l.lease_id = "a".repeat(31));
    wrong(|l| l.lease_id = "A".repeat(32));
    wrong(|l| l.job_id = "b".repeat(32));
    wrong(|l| l.workload.model_revision = "0".repeat(40));
    wrong(|l| l.items_start += 1);
    wrong(|l| l.items_end += 1);
    wrong(|l| l.shard_index += 1);
    wrong(|l| {
        l.shard_index = u32::MAX;
        l.items_start = 3;
        l.items_end = 3;
    });
    wrong(|l| l.runtime = MLX.into());
    wrong(|l| l.quoted_ncu = l.quoted_ncu.next_down());
    wrong(|l| l.expires_at = t0());
    wrong(|l| l.max_output_bytes = MAX_OUTPUT_BYTES + 1);
    wrong(|l| l.completions_to_score.push(0));
    assert!(job.check_lease(&lease, &offer(), 0.9, t0()).is_err());
    let mut needs = offer();
    needs.vram_gb = 15;
    assert!(!job.fits(&needs));
    needs.vram_gb = 16;
    needs.primitives = vec![WorkloadPrimitive::EvalShard];
    assert!(!job.fits(&needs));
    needs.primitives.push(WorkloadPrimitive::DataSynth);
    assert!(job.fits(&needs));
    needs.runtimes.remove(0);
    assert!(job.check_lease(&lease, &needs, 1.0, t0()).is_err());
}

#[tokio::test]
async fn a_score_names_one_text_and_costs_what_the_sample_costs() {
    let (job, mut lease) = job_and_lease().await;
    lease.output_to_score = Some("2".repeat(64));
    let check = |lease: &Lease| job.check_lease(lease, &offer(), 1.0, t0());
    for places in [vec![], vec![0, 0], vec![2, 1], vec![4]] {
        lease.quoted_ncu = job.manifest.scoring_price(places.len() as u32);
        lease.completions_to_score = places;
        assert!(check(&lease).is_err());
    }
    lease.completions_to_score = vec![2];
    lease.quoted_ncu = 1.0;
    assert!(check(&lease).is_err());
    lease.quoted_ncu = 0.75;
    check(&lease).unwrap();
    lease.output_to_score = Some("../a".into());
    assert!(check(&lease).is_err());
}

#[tokio::test]
async fn only_jobs_with_readable_answers_go_into_the_request() {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    let broker = Arc::new(open(&config));
    let id = bob().id();
    let offer = offer();
    let ask = || {
        broker.ask_peer(
            HOME,
            &id,
            &offer,
            1.0,
            Instant::now() + Duration::from_secs(30),
        )
    };
    // The missing answer is on the second shard. Inspect the whole dataset.
    relay::scored(&home, &config, "{\"a\":2}\n{\"a\":\"?\"}\n");
    assert!(ask().await.unwrap().is_none());
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 0);
    let job = relay::scored(&home, &config, "{\"a\":2}\n{\"a\":3}\n");
    let work = ask().await.unwrap().unwrap();
    assert_eq!(work.lease.job_id, job);
    assert_eq!(work.answers, [2.0 + f64::from(work.lease.items_start)]);
    assert_eq!(work.signed, home.broker.signed_manifest(&job).unwrap());
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 1);
}

#[tokio::test]
async fn both_the_offer_and_credit_limit_are_applied_before_borrowing() {
    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    home.submit(&manifest("open", 4));
    let id = bob().id();
    let offer = offer();
    let ask = async |config: &hearth_daemon::GuildConfig, limit| {
        Arc::new(open(config))
            .ask_peer(
                HOME,
                &id,
                &offer,
                limit,
                Instant::now() + Duration::from_secs(30),
            )
            .await
            .unwrap()
    };
    config.peers[0].closing = true;
    assert!(ask(&config, 1.0).await.is_none());
    config.peers[0].closing = false;
    assert!(ask(&config, 0.5).await.is_none());
    config.approved_runtimes.remove(0);
    assert!(ask(&config, 1.0).await.is_none());
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 0);
    config.approved_runtimes.push(CUDA.into());
    assert!(ask(&config, 1.0).await.is_some());
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 1);
}

#[tokio::test]
async fn a_score_can_use_the_full_sample_but_no_more() {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    let manifest = manifest("large-sample", 33).replace("shard_size = 1", "shard_size = 33");
    let id = home.submit(&manifest);
    let peer = PeerBroker::new(&config, HOME).unwrap();
    let job = peer.job(&id).await.unwrap();
    assert_eq!(job.manifest.completions(0), 132);
    let mut lease = home.lend(&bob(), t0()).unwrap();
    lease.output_to_score = Some("4".repeat(64));
    for n in [128, 129] {
        lease.completions_to_score = (0..n).collect();
        lease.quoted_ncu = job.manifest.scoring_price(n);
        let result = job.check_lease(&lease, &offer(), 1.0, t0());
        assert_eq!(result.is_ok(), n == 128);
    }
}
