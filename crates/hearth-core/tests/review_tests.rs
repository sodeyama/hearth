//! Check a refutation with what the working Guild already has (RFC-0008 §5.3).

use hearth_core::review::Refutation;
use hearth_core::{
    AccountEntry, Identity, JobManifest, LeaseOutcome, Score, SecretKey, ShardReceipt,
    parse_manifest_toml,
};

fn key(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}

fn receipt(job: &JobManifest, n: u8, scores: &[f64]) -> ShardReceipt {
    let domain = if n == 1 {
        "other.example"
    } else {
        &job.metadata.guild
    };
    ShardReceipt {
        lease_id: format!("{n:032x}"),
        job_id: "b".repeat(32),
        shard_index: 0,
        output_sha256: "c".repeat(64),
        runtime: job.workload.runtimes[n as usize % 2].clone(),
        worker: Identity::new(format!("github:m{n}"), domain, key(n).public_key()),
        metrics: Default::default(),
        scores: scores.iter().map(|&v| Score::from([v, 0.0])).collect(),
        signature: String::new(),
    }
    .signed(&key(n))
}

fn job() -> JobManifest {
    let text = include_str!("../../../examples/gsm-hard-small.hearth.toml")
        .replace("rollouts_per_prompt = 4", "rollouts_per_prompt = 1")
        .replace("shard_size = 33", "shard_size = 2");
    parse_manifest_toml(&(text + "\npeers = true\n")).unwrap()
}

fn check(
    mine: &[f64],
    scores: Vec<ShardReceipt>,
    places: &[u32],
) -> Result<Refutation, &'static str> {
    let job = job();
    let requester = Identity::new(
        &job.metadata.author,
        &job.metadata.guild,
        key(0).public_key(),
    );
    let delivery = receipt(&job, 1, mine);
    let entry = AccountEntry {
        number: 1,
        lease_id: delivery.lease_id.clone(),
        outcome: LeaseOutcome::Refuted {
            scores,
            completions: places.to_vec(),
        },
    };
    let assigned: &[u32] = if mine.is_empty() { &[] } else { &[0, 1] };
    Refutation::check(&job, &requester, delivery, assigned, entry, &[4; 2])
}

const ODD: [f64; 2] = [20.0, -1.0];

fn pair() -> Vec<ShardReceipt> {
    let job = job();
    vec![receipt(&job, 2, &ODD), receipt(&job, 3, &ODD)]
}

#[test]
fn two_members_must_have_signed_for_this_text() {
    let valid = check(&[], pair(), &[0, 1]).unwrap();
    assert_eq!(valid.delivery().worker.handle, "github:m1");
    assert_eq!(valid.count(), 2);
    assert_eq!(valid.places(), [0, 1]);
    assert_eq!(valid.deciding(), pair());
    assert!(check(&[], vec![], &[]).is_err());
    assert!(check(&[], pair()[..1].to_vec(), &[0, 1]).is_err());
    for which in 0..13 {
        let mut scores = pair();
        let mut one = scores.pop().unwrap();
        let mut signer = key(3);
        match which {
            0 => one.job_id = "d".repeat(32),
            1 => one.shard_index += 1,
            2 => one.output_sha256 = "d".repeat(64),
            3 => one.runtime = "another".into(),
            4 => one.scores.clear(),
            5 => one.scores.push(Score::from([1.0, 2.0])),
            6 => {
                one.metrics.insert("pass_rate".into(), 1.0);
            }
            7 => one.lease_id.clone_from(&scores[0].lease_id),
            8 => one.worker.guild_domain = "another.example".into(),
            9 => one.worker.handle = "github:M2".into(),
            10 => one.worker.handle = "github:M1".into(),
            11 => one.worker.handle = "github:Sodeyama".into(),
            _ => {
                signer = key(2);
                one.worker.public_key = signer.public_key();
            }
        }
        scores.push(one.signed(&signer));
        assert!(check(&[], scores, &[0, 1]).is_err(), "{which}");
    }
    let mut scores = pair();
    scores[0].scores[1].foreign = 1.0;
    assert!(check(&[], scores, &[0, 1]).is_err());
    assert!(check(&[], pair(), &[0]).is_err());
}

#[test]
fn a_scoring_lease_pins_one_specific_sample() {
    let mut job = job();
    job.scheduling.shard_size = 129;
    let requester = Identity::new(
        &job.metadata.author,
        &job.metadata.guild,
        key(0).public_key(),
    );
    let delivery = receipt(&job, 1, &[1.0; 128]);
    let places: Vec<u32> = (0..128).collect();
    let result = |assigned: &[u32]| {
        let entry = AccountEntry {
            number: 2,
            lease_id: delivery.lease_id.clone(),
            outcome: LeaseOutcome::Refuted {
                scores: vec![receipt(&job, 2, &[2.0; 128]), receipt(&job, 3, &[2.0; 128])],
                completions: places.clone(),
            },
        };
        Refutation::check(
            &job,
            &requester,
            delivery.clone(),
            assigned,
            entry,
            &[5; 129],
        )
    };
    assert!(result(&places).is_ok());
    assert!(result(&(1..129).collect::<Vec<_>>()).is_err());
    assert!(result(&[]).is_err());
}
