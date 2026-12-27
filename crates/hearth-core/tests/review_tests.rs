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

fn scored(values: [f64; 2]) -> [Score; 2] {
    values.map(|n| Score::from([n, 0.0]))
}

#[test]
fn the_same_scores_can_clear_a_writer_and_contradict_a_scorer() {
    let job = job();
    let fits = [0.0, -1.0];
    let witnesses = || vec![receipt(&job, 2, &fits), receipt(&job, 3, &fits)];
    let writer = check(&[], witnesses(), &[0, 1]).unwrap();
    let scorer = check(&[1.0, -1.0], witnesses(), &[0, 1]).unwrap();
    let local = scored(fits);
    let review = writer.review(&local).unwrap();
    assert!(!review.supported && !review.repeated && !review.confirmed());
    assert_eq!(review.comparisons[0].matches_delivery, None);
    let review = scorer.review(&local).unwrap();
    assert!(review.confirmed());
    assert_eq!(review.comparisons[0].matches_delivery, Some(false));
    assert_eq!(review.comparisons[1].matches_delivery, Some(true));
    let repeated = scorer.review(&scored([1.0, -1.0])).unwrap();
    assert!(!repeated.repeated && !repeated.confirmed());
    let agrees = check(&fits, witnesses(), &[0, 1]).unwrap();
    assert!(!agrees.review(&local).unwrap().supported);
}

#[test]
fn every_place_of_every_score_counts_even_if_the_verdict_stands() {
    let writer = check(&[], pair(), &[0, 1]).unwrap();
    let mut local = scored(ODD);
    assert!(writer.review(&local).unwrap().confirmed());
    local[1].foreign = 0.051;
    let review = writer.review(&local).unwrap();
    assert!(review.repeated && review.supported && !review.confirmed());
    assert_eq!(review.comparisons[0].matches, [true, true]);
    assert_eq!(review.comparisons[1].matches, [false, false]);
    assert_eq!(review.comparisons[1].foreign_rank, 1);
    assert_eq!(review.comparisons[1].temperature_rank, 2);
    assert!(writer.review(&local[..1]).is_err());
    local[1].foreign = f64::INFINITY;
    assert!(writer.review(&local).is_err());

    let mut scores = pair();
    scores[1] = receipt(&job(), 3, &[20.0, -0.96]);
    let writer = check(&[], scores, &[0, 1]).unwrap();
    let review = writer.review(&scored([20.0, -1.04])).unwrap();
    assert_eq!(review.comparisons[1].matches, [true, false]);
    assert!(review.supported && !review.confirmed());
}

#[test]
fn a_tie_break_can_agree_with_both_sides_of_a_disagreement() {
    let job = job();
    let votes = |tie| {
        vec![
            receipt(&job, 2, &[20.0, -1.04]),
            receipt(&job, 3, &[20.0, -0.96]),
            receipt(&job, 4, &[20.0, tie]),
        ]
    };
    let review = |scores| {
        check(&[], scores, &[0, 1])
            .unwrap()
            .review(&scored(ODD))
            .unwrap()
    };
    assert!(review(votes(-1.0)).confirmed());
    assert!(!review(votes(-0.95)).supported);
    assert!(!review(votes(-1.05)).supported);
    assert!(!review(votes(-1.0)[..2].to_vec()).supported);
    let mut extra = pair();
    extra.push(receipt(&job, 4, &ODD));
    assert!(!review(extra).supported);
}

#[test]
fn two_nearly_equal_scores_can_fall_on_opposite_sides_of_the_limit() {
    let job = job();
    let lower = [17.95, 0.0];
    let higher = [18.0, 0.0];
    let votes = vec![receipt(&job, 2, &lower), receipt(&job, 3, &higher)];
    let review = check(&[], votes, &[0, 1])
        .unwrap()
        .review(&scored(higher))
        .unwrap();
    assert_eq!(review.comparisons[0].matches, [true, true]);
    assert!(!review.supported && review.repeated && !review.confirmed());
}
