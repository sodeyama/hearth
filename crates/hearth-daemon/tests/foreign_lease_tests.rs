//! A lease can be signed by the right broker and still be wrong.

mod home;
mod relay;
mod wire;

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
