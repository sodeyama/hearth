//! How often a Guild audits the texts of a peer (RFC-0008 §5.2).

use hearth_core::{PeerRecord, Standing};

const PRICE: f64 = 0.2;
/// The lowest rate that a manifest can ask for.
const LOW: f64 = 0.01;

fn passed(texts: u32, price: f64) -> PeerRecord {
    let mut record = PeerRecord::default();
    for _ in 0..texts {
        record.text_passed(price);
    }
    record
}

#[test]
fn the_first_fifty_texts_are_always_audited() {
    for price in [0.01, 0.07, PRICE, 0.3, 1.1, 10.0] {
        assert_eq!(passed(0, price).audit_rate(price, LOW), 1.0);
        assert_eq!(passed(49, price).audit_rate(price, LOW), 1.0);
        assert_eq!(passed(50, price).audit_rate(price, LOW), 0.1);
    }
}

#[test]
fn a_job_can_ask_for_more_audits_but_not_for_fewer() {
    let record = passed(50, PRICE);
    let rates = [LOW, 0.1, 0.5, 1.0].map(|rate| record.audit_rate(PRICE, rate));
    assert_eq!(rates, [0.1, 0.1, 0.5, 1.0]);
}

#[test]
fn trust_from_cheap_texts_does_not_cover_expensive_ones() {
    let record = passed(1_000, 0.01);
    assert_eq!(record.audit_rate(PRICE, LOW), 0.1);
    assert_eq!(record.audit_rate(PRICE * 1.01, LOW), 1.0);
    assert_eq!(record.audit_rate(10.0, LOW), 1.0);
}

#[test]
fn a_case_ends_the_trust_and_closing_it_does_not_bring_it_back() {
    let mut record = passed(1_000, PRICE);
    assert_eq!(record.audit_rate(PRICE, LOW), 0.1);
    record.open_cases = 1;
    assert_eq!(record.standing(), Standing::Doubted);
    assert_eq!(record.audit_rate(PRICE, LOW), 1.0);
    // Good work does not make up for it.
    record.text_passed(1_000.0);
    assert_eq!(record.audit_rate(PRICE, LOW), 1.0);

    record.close_case();
    assert_eq!(record.standing(), Standing::Trusted);
    assert_eq!(record, passed(0, PRICE));

    // Each case needs a look of its own.
    record.open_cases = 3;
    assert_eq!(record.standing(), Standing::Stopped);
    record.close_case();
    assert_eq!(record.open_cases, 2);
    for _ in 0..3 {
        record.close_case();
    }
    assert_eq!(record.standing(), Standing::Trusted);
}

// ---- The table in RFC-0008 §5.2 ---------------------------------------------

/// Numbers in `[0, 1)` that are the same in each run of the test (SplitMix64).
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((mixed ^ (mixed >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// What a peer gets away with in 5,000 shards if no operator does anything.
struct Outcome {
    /// Median of the shards until it gets no more, if that happens.
    stopped_after: Option<usize>,
    /// Mean of the invented texts that were accepted, and what 95 % of the runs stay below.
    accepted: f64,
    accepted_at_most: usize,
}

fn simulate(invents: impl Fn(usize, f64, &mut Dice) -> bool) -> Outcome {
    const RUNS: usize = 600;
    const SHARDS: usize = 5_000;
    let mut dice = Dice(1);
    let (mut stops, mut accepted) = (vec![], vec![]);
    for _ in 0..RUNS {
        let (mut record, mut unnoticed, mut stop) = (PeerRecord::default(), 0, usize::MAX);
        for shard in 0..SHARDS {
            let rate = record.audit_rate(PRICE, LOW);
            let invented = invents(shard, rate, &mut dice);
            match (dice.roll() < rate, invented) {
                (true, true) => record.open_cases += 1,
                (true, false) => record.text_passed(PRICE),
                (false, true) => unnoticed += 1,
                (false, false) => {}
            }
            if record.standing() == Standing::Stopped {
                stop = shard + 1;
                break;
            }
        }
        stops.push(stop);
        accepted.push(unnoticed);
    }
    stops.sort_unstable();
    accepted.sort_unstable();
    Outcome {
        stopped_after: Some(stops[RUNS / 2]).filter(|&stop| stop <= SHARDS),
        accepted: accepted.iter().sum::<usize>() as f64 / RUNS as f64,
        accepted_at_most: accepted[RUNS * 95 / 100],
    }
}

#[test]
fn a_peer_that_invents_texts_is_stopped() {
    let everything = simulate(|_, _, _| true);
    assert_eq!(everything.stopped_after, Some(3));
    assert_eq!(everything.accepted, 0.0);

    let every_second = simulate(|shard, _, _| shard % 2 == 1);
    assert_eq!(every_second.stopped_after, Some(6));
    assert_eq!(every_second.accepted, 0.0);

    let one_in_five = simulate(|_, _, dice| dice.roll() < 0.2);
    let stopped_after = one_in_five.stopped_after.unwrap();
    assert!((12..=16).contains(&stopped_after), "{stopped_after}");
    assert!(one_in_five.accepted < 0.1, "{}", one_in_five.accepted);

    let one_in_fifty = simulate(|_, _, dice| dice.roll() < 0.02);
    let stopped_after = one_in_fifty.stopped_after.unwrap();
    assert!((135..=180).contains(&stopped_after), "{stopped_after}");
    let accepted = one_in_fifty.accepted;
    assert!((2.0..=4.0).contains(&accepted), "{accepted}");
}

/// The most that is left to gain. Whoever keeps to it is not stopped, but gets no further.
#[test]
fn a_peer_that_invents_texts_only_while_it_is_trusted_gains_little() {
    let careful = simulate(|_, rate, _| rate < 1.0);
    assert_eq!(careful.stopped_after, None);
    let accepted = careful.accepted;
    assert!((8.0..=10.0).contains(&accepted), "{accepted}");
    let at_most = careful.accepted_at_most;
    assert!((23..=33).contains(&at_most), "{at_most}");
}
