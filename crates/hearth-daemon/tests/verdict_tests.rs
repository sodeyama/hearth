//! What a broker makes of the texts and scores of peers (RFC-0008 §5 and §6.1), with
//! injected time and dice.

mod home;

use std::process::Command;
use std::sync::atomic::Ordering;

use chrono::Duration;
use hearth_core::{AccountEntry, GuildAccount, LeaseOutcome, fits_model};
use hearth_daemon::{BrokerError, broker_key};
use home::*;

/// The window for one more score.
fn day() -> Duration {
    Duration::hours(24)
}

/// What the account of a peer says about each result, in short.
fn outcomes(entries: &[AccountEntry]) -> Vec<String> {
    let short = |entry: &AccountEntry| match &entry.outcome {
        LeaseOutcome::Paid { ncu } => format!("paid {ncu}"),
        LeaseOutcome::Refuted { scores, .. } => format!("refuted by {}", scores.len()),
        LeaseOutcome::Unpaid { reason } => reason.clone(),
    };
    entries.iter().map(short).collect()
}

const UNSEEN: &str = "nobody whose score counts came in time";
const DISPUTED: &str = "members did not agree about the text";
const NO_HELP: &str = "the score did not help to decide";

impl Home {
    /// The account as a peer would check it, from the first entry on.
    fn account(&self, peer: &str) -> (GuildAccount, Vec<AccountEntry>) {
        let signed = self.broker.account_for(peer, 0).unwrap();
        let key = broker_key(&self.config.data_dir).unwrap().public_key();
        let (account, entries) = GuildAccount::default()
            .follow(&signed, HOME, peer, &key)
            .unwrap();
        (account, entries.to_vec())
    }

    fn outcomes(&self, peer: &str) -> Vec<String> {
        outcomes(&self.account(peer).1)
    }

    fn balance(&self, member: &Node) -> f64 {
        let status = self.broker.member_status(&member.id(), t0()).unwrap();
        status.balance_ncu
    }

    /// Verified, audited, failed, and open shards of the only job.
    fn shards(&self) -> [u32; 4] {
        let shards = self.broker.jobs().unwrap().remove(0).shards;
        [shards.verified, shards.audited, shards.failed, shards.open]
    }
}

// ---- Texts of a peer --------------------------------------------------------

#[test]
fn a_text_that_two_members_confirm_is_owed_to_the_guild_of_its_writer() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    let before = home.balance(&home.alice);
    let output = home.write(&bob());
    assert_eq!(home.outcomes(AWAY), [""; 0], "nobody has decided yet");
    let [m1, m2, m3, _] = &home.members;
    home.score(m1, &output, &FITTING);
    assert_eq!(home.shards(), [0, 0, 0, 1]);
    home.score(m2, &output, &FITTING);

    assert_eq!(home.shards(), [1, 1, 0, 0]);
    assert_eq!(home.outcomes(AWAY), ["paid 1"]);
    assert_eq!(home.account(AWAY).0.total_ncu, 1.0);
    assert_eq!(home.outcomes(THIRD), [""; 0]);
    // The requester pays for the text and two scores, members get theirs at once.
    assert_eq!(home.balance(&home.alice) - before, -3.0);
    let earned = [m1, m2, m3].map(|member| home.balance(member));
    assert_eq!(earned, [1.0, 1.0, 0.0]);
    assert_eq!(home.reserved(), 0.0);
}

#[test]
fn a_peer_can_check_why_a_text_was_refuted() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    let (lease, output) = home.write_at(&bob(), t0());
    for member in &home.members[..2] {
        home.score(member, &output, &ODD);
    }
    let (account, entries) = home.account(AWAY);
    assert_eq!((account.number, account.total_ncu), (1, 0.0));
    assert_eq!(entries[0].lease_id, lease.lease_id);
    let LeaseOutcome::Refuted {
        scores,
        completions,
    } = &entries[0].outcome
    else {
        panic!("{entries:?}");
    };
    assert_eq!(*completions, [0, 1, 2, 3]);
    let scorers: Vec<_> = scores.iter().map(|score| &score.worker).collect();
    let members = home.members.each_ref().map(|member| &member.identity);
    assert_eq!(scorers, members[..2]);
    for score in scores {
        score.verify_signature().unwrap();
        assert!(!fits_model(&score.scores));
        assert_eq!(score.scores.len(), completions.len());
        assert_eq!(
            score.output_sha256,
            receipt(&bob(), &lease, &output, &[]).output_sha256
        );
    }

    // Nobody from there gets the shard again. Whoever refuted the text may write the next.
    assert_eq!(home.shards(), [0, 0, 0, 1]);
    assert!(home.try_lend(&bob(), t0()).is_err());
    assert!(home.lend(&eve(), t0()).is_none());
    let lease = home.lease(&home.members[0], t0()).unwrap();
    assert_eq!(lease.output_to_score, None);
    // The scores were right, so the requester has paid for them.
    assert_eq!(home.balance(&home.members[0]), 1.0);
}

#[test]
fn a_text_that_nobody_scores_is_not_accepted() {
    for by_peer in [true, false] {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let writer = if by_peer {
            bob()
        } else {
            home.members[3].clone()
        };
        home.write(&writer);
        home.broker.tick(t0() + day()).unwrap();
        // The Guild vouches for a member, but not for somebody from elsewhere.
        assert_eq!(
            home.shards(),
            [u32::from(!by_peer), 0, 0, u32::from(by_peer)]
        );
        if by_peer {
            assert_eq!(home.outcomes(AWAY), [UNSEEN]);
            // It is not to blame, so it may try again.
            home.stay_awake(t0() + day());
            let lease = home.lend(&eve(), t0() + day()).unwrap();
            assert_eq!(lease.output_to_score, None);
        }
    }
}

#[test]
fn one_member_alone_can_accept_the_text_of_a_peer() {
    // The scores of the member, whether they have a case, and what the peer gets.
    for (scores, has_case, expected) in [
        (&FITTING, false, "paid 1"),
        (&FITTING, true, UNSEEN),
        (&ODD, false, DISPUTED),
        (&ODD, true, UNSEEN),
    ] {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let output = home.write(&bob());
        let [m1, ..] = &home.members;
        home.score(m1, &output, scores);
        if has_case {
            home.open_case(m1);
        }
        let later = t0() + day();
        home.broker.tick(later).unwrap();
        assert_eq!(home.outcomes(AWAY), [expected]);
        let paid = expected == "paid 1";
        assert_eq!(home.shards(), [u32::from(paid), 0, 0, u32::from(!paid)]);
        assert_eq!(home.balance(m1), f64::from(u8::from(paid)));
        // Unless nobody who counts has contradicted it, the peer leaves the shard to others.
        home.stay_awake(later);
        assert_eq!(home.lend(&eve(), later).is_some(), expected == UNSEEN);
    }
}

#[test]
fn a_shard_starts_over_if_members_do_not_agree_about_the_text_of_a_peer() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    let output = home.write(&bob());
    let [m1, m2, m3, m4] = &home.members;
    home.score(m1, &output, &FITTING);
    home.score(m2, &output, &ODD);
    let later = t0() + day();
    home.broker.tick(later).unwrap();
    assert_eq!(home.outcomes(AWAY), [DISPUTED]);
    assert_eq!(
        home.shards(),
        [0, 0, 0, 1],
        "one member who lies does not end it"
    );
    let nobody = [m1, m2].map(|member| home.balance(member));
    assert_eq!(nobody, [0.0; 2]);
    let cases = home.broker.members(later).unwrap();
    assert!(cases.iter().all(|member| member.open_cases == 0));
    let file = home.broker.peer_case_file(AWAY).unwrap();
    assert_eq!((file.open_cases, file.lost.len()), (0, 1));
    assert!(file.lost[0].is_undecided, "the operator should have a look");

    // The peer could wait for a friend to be the only one awake.
    home.stay_awake(later);
    assert!(home.lend(&bob(), later).is_none());
    assert!(home.lend(&eve(), later).is_none());
    // Those who scored could hand in the same text as their own.
    for member in [m1, m2] {
        assert!(home.lease(member, later).is_none());
    }
    // But they score the next one, even if it is the same.
    let (_, again) = home.write_at(&zoe(), later);
    assert_eq!(again, output);
    assert!(home.lend(&bob(), later).is_none());
    home.score_at(m1, &again, &FITTING, later);
    home.score_at(m2, &again, &ODD, later);
    home.score_at(m3, &again, &FITTING, later);
    assert_eq!(home.outcomes(THIRD), ["paid 1"]);
    let open_cases = [m1, m2, m3, m4].map(|member| {
        let status = home.broker.member_status(&member.id(), later);
        status.unwrap().open_cases
    });
    assert_eq!(open_cases, [0, 1, 0, 0]);
}

#[test]
fn a_member_with_a_case_does_not_score_the_next_text() {
    for has_case in [true, false] {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let output = home.write(&bob());
        let [m1, m2, ..] = &home.members;
        home.score(m1, &output, &FITTING);
        home.score(m2, &output, &ODD);
        let later = t0() + day();
        home.broker.tick(later).unwrap();
        let mia = node("mia", HOME, 6);
        home.broker.add_member(mia.identity.clone(), later).unwrap();
        assert_eq!(home.outcomes(AWAY), [DISPUTED]);
        home.write_at(&mia, later);
        if has_case {
            home.open_case(m1);
        }
        assert_eq!(home.lease(m1, later).is_some(), !has_case);
    }
}

#[test]
fn a_peer_whose_text_was_contradicted_may_score_the_next_one() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    let output = home.write(&bob());
    let [m1, m2, m3, _] = &home.members;
    home.score(m1, &output, &FITTING);
    home.score(m2, &output, &ODD);
    let later = t0() + day();
    home.broker.tick(later).unwrap();
    home.stay_awake(later);
    let (_, next) = home.write_at(m3, later);
    home.score_at(&bob(), &next, &FITTING, later);
    home.score_at(m1, &next, &FITTING, later);
    assert_eq!(home.outcomes(AWAY), [DISPUTED, "paid 1"]);
}

#[test]
fn members_who_differ_about_the_text_of_a_member_still_end_the_shard() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    let output = home.write(&home.members[3]);
    home.score(&home.members[0], &output, &FITTING);
    home.score(&home.members[1], &output, &ODD);
    home.broker.tick(t0() + day()).unwrap();
    assert_eq!(home.shards(), [0, 0, 1, 0]);
}

/// Bob joins this Guild, with another key or in another spelling. Somebody else does, too.
fn joiners() -> [(Node, bool); 4] {
    [
        (node("Bob", HOME, 30), true),
        (node("robert", HOME, 20), true),
        (node("carol", HOME, 30), false),
        (node("bo", HOME, 30), false),
    ]
}

impl Home {
    fn join(&self, member: &Node) {
        let identity = member.identity.clone();
        self.broker.add_member(identity, t0()).unwrap();
    }
}

#[test]
fn whoever_joins_later_does_not_score_what_they_wrote_for_another_guild() {
    for (joins, is_bob) in joiners() {
        let home = guild(3);
        home.submit(&manifest("job", 1));
        let output = home.write(&bob());
        home.join(&joins);
        let lease = home.lease(&joins, t0());
        assert_eq!(lease.is_some(), !is_bob, "{}", joins.id());
        // Otherwise a true score of his would leave honest members without a verdict.
        if let Some(lease) = lease {
            home.hand_in(&joins, &lease, &output, &FITTING);
        } else {
            home.score(&home.members[0], &output, &FITTING);
        }
        home.score(&home.members[1], &output, &FITTING);
        assert_eq!(home.outcomes(AWAY), ["paid 1"]);
        assert_eq!(home.balance(&home.members[1]), 1.0);
    }
}

#[test]
fn whoever_joins_later_does_not_score_a_text_twice() {
    for (joins, is_bob) in joiners() {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let output = home.write(&home.members[0]);
        home.score(&bob(), &output, &FITTING);
        home.join(&joins);
        assert_eq!(home.lease(&joins, t0()).is_some(), !is_bob);
    }
}

#[test]
fn whoever_joins_later_gets_no_second_try() {
    for (joins, is_bob) in joiners() {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        home.cheat(&bob());
        home.join(&joins);
        assert_eq!(home.lease(&joins, t0()).is_some(), !is_bob);
    }
}

#[test]
fn whoever_joins_later_does_not_count_if_they_had_the_shard() {
    for (joins, is_bob) in joiners() {
        let home = guild(3);
        home.submit(&manifest("job", 1));
        home.cheat(&bob());
        home.join(&joins);
        if let Some(lease) = home.lease(&joins, t0()) {
            home.give_up(&joins.id(), &lease, t0());
        }
        // One of the three falls silent, so it depends on the new one.
        let silent = "DELETE FROM offers WHERE member_id = ?1";
        let id = home.members[2].id();
        assert_ne!(home.db().execute(silent, [id]).unwrap(), 0);
        assert_eq!(home.lend(&zoe(), t0()).is_some(), !is_bob, "{}", joins.id());
    }
}

#[test]
fn a_peer_cannot_keep_others_away_under_their_name() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    home.write(&home.members[0]);
    let key = bob().key;
    let mut borrowed = node("eve", THIRD, 60);
    borrowed.identity.public_key = key.public_key();
    let lease = home.lend(&borrowed, t0()).unwrap();
    assert!(lease.output_to_score.is_some());
    home.give_up(THIRD, &lease, t0());
    assert!(home.lend(&zoe(), t0()).is_none());
    for worker in [bob(), eve()] {
        let lease = home.lend(&worker, t0());
        assert!(lease.is_some_and(|lease| lease.output_to_score.is_some()));
        home.db()
            .execute("DELETE FROM leases WHERE state = 'active'", [])
            .unwrap();
    }
}

// ---- Scores of a peer -------------------------------------------------------

#[test]
fn a_peer_earns_with_a_score_that_a_member_confirms() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    let [writer, m2, ..] = &home.members;
    let output = home.write(writer);
    home.score(&bob(), &output, &FITTING);
    assert_eq!(home.shards(), [0, 0, 0, 1]);
    home.score(m2, &output, &FITTING);
    assert_eq!(home.shards(), [1, 1, 0, 0]);
    assert_eq!(home.outcomes(AWAY), ["paid 1"]);
    let earned = [writer, m2].map(|member| home.balance(member));
    assert_eq!(earned, [1.0; 2]);
}

#[test]
fn a_lone_score_of_a_peer_decides_nothing() {
    for scores in [&FITTING, &ODD] {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let output = home.write(&home.members[0]);
        home.score(&bob(), &output, scores);
        home.broker.tick(t0() + day()).unwrap();
        // As if nobody had looked at the text.
        assert_eq!(home.shards(), [1, 0, 0, 0]);
        assert_eq!(home.outcomes(AWAY), [NO_HELP]);
        assert_eq!(home.balance(&home.members[0]), 1.0);
    }
}

#[test]
fn a_peer_cannot_blame_a_member_or_end_their_shard() {
    // What a member and the peer say, and how it ends for the peer. A score that was set
    // aside is still judged.
    for (by_member, by_peer, expected) in
        [(FITTING, ODD, "refuted by 2"), (MADE_UP, FITTING, "paid 1")]
    {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let [writer, m2, m3, m4] = &home.members;
        let output = home.write(writer);
        home.score(&bob(), &output, &by_peer);
        home.score(m2, &output, &by_member);
        let later = t0() + day();
        home.broker.tick(later).unwrap();
        // Two members who differ like that would have ended the shard.
        assert_eq!(home.shards(), [0, 0, 0, 1]);
        assert_eq!(home.outcomes(AWAY), [""; 0]);
        assert_eq!(home.read::<u32>("SELECT SUM(set_aside) FROM leases"), 1);
        // No other peer takes its place.
        home.stay_awake(later);
        assert!(home.lend(&zoe(), later).is_none());

        home.score_at(m3, &output, &FITTING, later);
        if by_member == MADE_UP {
            assert_eq!(home.shards(), [0, 0, 0, 1]);
            home.score_at(m4, &output, &FITTING, later);
        }
        assert_eq!(home.shards(), [1, 1, 0, 0]);
        assert_eq!(home.outcomes(AWAY), [expected]);
    }
}

#[test]
fn two_scores_do_not_refute_the_text_of_a_member_if_one_is_from_a_peer() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    let [honest, mallory, m3, m4] = &home.members;
    let output = home.write(honest);
    home.score(mallory, &output, &ODD);
    home.score(&bob(), &output, &ODD);
    assert_eq!(home.shards(), [0, 0, 0, 1]);
    home.score(m3, &output, &FITTING);
    home.score(m4, &output, &FITTING);
    assert_eq!(home.shards(), [1, 1, 0, 0]);
    assert_eq!(home.outcomes(AWAY), ["refuted by 2"]);
    let cases = home.members.each_ref().map(|member| {
        let status = home.broker.member_status(&member.id(), t0());
        status.unwrap().open_cases
    });
    assert_eq!(cases, [0, 1, 0, 0]);
}

#[test]
fn a_score_is_set_aside_at_most_once() {
    // Everybody comes at the last moment and says something else, so each score takes a
    // whole window. One more can pass while nobody settles the first dispute.
    for (nobody_comes, windows) in [(false, 4), (true, 5)] {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let [writer, m2, m3, m4] = &home.members;
        let output = home.write(writer);
        let almost = day() - Duration::seconds(1);
        let mut now = t0() + almost;
        home.stay_awake(now);
        home.score_at(&bob(), &output, &ODD, now);
        now += almost;
        home.score_at(m2, &output, &FITTING, now);
        if nobody_comes {
            now += day();
            home.broker.tick(now).unwrap();
        }
        now += almost;
        home.score_at(m3, &output, &MADE_UP, now);
        assert_eq!(home.shards(), [0, 0, 0, 1]);
        let set_aside = "SELECT SUM(set_aside) FROM leases";
        assert_eq!(home.read::<u32>(set_aside), 1, "three who differ");
        now += almost;
        home.score_at(m4, &output, &[3.0, 3.0, 3.0, 3.0], now);
        assert_eq!(home.shards(), [0, 0, 1, 0]);
        assert_eq!(home.outcomes(AWAY), ["the results contradict each other"]);
        assert_eq!((now - t0()).num_hours(), windows * 24 - 1);
    }
}

// ---- Cancelled jobs (RFC-0008 §5.1, point 7) --------------------------------

impl Home {
    /// Whether the only job has closed.
    fn is_closed(&self) -> bool {
        self.broker.jobs().unwrap()[0].closed_at.is_some()
    }
}

#[test]
fn a_cancelled_job_waits_until_the_text_of_a_peer_is_decided() {
    // Whether the job was cancelled before he hands it in, or after, or after one score.
    for step in 0..3 {
        for (scores, outcome) in [(&FITTING, "paid 1"), (&ODD, "refuted by 2")] {
            let home = guild(4);
            home.roll(false);
            let job = home.submit(&manifest("job", 3));
            let lease = home.lend(&bob(), t0()).unwrap();
            if step == 0 {
                home.cancel(&job, t0());
            }
            let output = home.finish(&bob(), &lease, t0());
            if step == 1 {
                home.cancel(&job, t0());
            }
            home.score(&home.members[0], &output, scores);
            if step == 2 {
                home.cancel(&job, t0());
            }
            home.broker.tick(t0() + day() - Duration::hours(1)).unwrap();
            assert!(!home.is_closed());
            assert_eq!(home.outcomes(AWAY), [""; 0]);
            home.score(&home.members[1], &output, scores);
            assert!(home.is_closed(), "nobody writes it again");
            assert_eq!(home.outcomes(AWAY), [outcome]);
            assert_eq!(home.reserved(), 0.0);
        }
    }
}

#[test]
fn a_cancelled_job_closes_even_if_nobody_looks_at_the_text_of_a_peer() {
    let home = guild(4);
    let job = home.submit(&manifest("job", 1));
    home.write(&bob());
    home.cancel(&job, t0());
    home.broker.tick(t0() + day()).unwrap();
    assert!(home.is_closed());
    assert_eq!(home.outcomes(AWAY), [UNSEEN]);
}

#[test]
fn a_cancelled_job_waits_until_the_score_of_a_peer_is_decided() {
    // Whether the job was cancelled before he hands it in, or after.
    for before in [true, false] {
        let home = guild(4);
        let job = home.submit(&manifest("job", 1));
        let output = home.write(&home.members[0]);
        let lease = home.lend(&bob(), t0()).unwrap();
        assert!(lease.output_to_score.is_some());
        if before {
            home.cancel(&job, t0());
        }
        home.hand_in(&bob(), &lease, &output, &FITTING);
        if !before {
            home.cancel(&job, t0());
        }
        assert!(!home.is_closed());
        home.score(&home.members[1], &output, &FITTING);
        assert!(home.is_closed());
        assert_eq!(home.outcomes(AWAY), ["paid 1"]);
    }
}

#[test]
fn a_cancelled_job_does_not_wait_for_a_member_because_there_are_peers() {
    let home = guild(4);
    let job = home.submit(&manifest("job", 2));
    let writers = [&home.members[0], &bob()];
    let leases = writers.map(|writer| home.ask(writer, t0()).unwrap());
    for (writer, lease) in writers.into_iter().zip(&leases) {
        home.finish(writer, lease, t0());
    }
    home.cancel(&job, t0());
    assert_eq!(home.shards(), [1, 0, 0, 1]);
    assert_eq!(home.balance(&home.members[0]), 1.0);
    // Nobody from elsewhere gets anything more of it.
    assert!(home.lend(&zoe(), t0()).is_none());
}

#[test]
fn a_cancelled_job_does_not_wait_for_members_to_settle_a_dispute() {
    let home = guild(4);
    let job = home.submit(&manifest("job", 1));
    let output = home.write(&home.members[0]);
    home.score(&home.members[1], &output, &FITTING);
    home.score(&home.members[2], &output, &ODD);
    assert!(!home.is_closed());
    home.cancel(&job, t0());
    assert!(home.is_closed());
}

// ---- Who hands it in --------------------------------------------------------

#[test]
fn a_receipt_counts_only_with_the_key_of_the_worker_who_got_the_lease() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    let lease = home.lend(&bob(), t0()).unwrap();
    let output = text(lease.items_start, "text ");
    let store = |holder: &str| {
        let stored = home
            .broker
            .store_output(holder, &lease.lease_id, output.as_bytes(), t0());
        stored.is_ok()
    };
    assert!(!store(THIRD));
    assert!(store(AWAY));
    let send = |holder: &str, by: &Node| {
        let receipt = receipt(by, &lease, &output, &[]);
        home.broker
            .submit_receipt(holder, &lease.lease_id, &receipt, t0())
            .map_err(|err| err.to_string())
    };
    // Somebody else from there, the same name with another key, and the same key elsewhere.
    for other in [eve(), node("bob", AWAY, 40), node("bob", THIRD, 20)] {
        let refused = send(AWAY, &other).unwrap_err();
        assert_eq!(refused, "the receipt does not match the lease");
    }
    assert_eq!(send(THIRD, &bob()).unwrap_err(), "unknown lease");
    assert_eq!(send(&bob().id(), &bob()).unwrap_err(), "unknown lease");
    // It arrives twice, before and after there is a verdict.
    for _ in 0..2 {
        send(AWAY, &bob()).unwrap();
    }
    for member in &home.members[..2] {
        home.score(member, &output, &FITTING);
    }
    send(AWAY, &bob()).unwrap();
    assert_eq!(home.outcomes(AWAY), ["paid 1"]);
}

// ---- The account ------------------------------------------------------------

#[test]
fn an_account_goes_on_after_a_restart_and_its_past_does_not_change() {
    let mut home = guild(4);
    home.submit(&manifest("job", 3));
    let mut known = GuildAccount::default();
    let mut totals = vec![];
    for (writer, scores) in [(bob(), &FITTING), (eve(), &ODD), (bob(), &FITTING)] {
        let output = home.write(&writer);
        for member in &home.members[..2] {
            home.score(member, &output, scores);
        }
        home.broker = open(&home.config);
        // The peer asks only for what is new, and can check it.
        let signed = home.broker.account_for(AWAY, known.number).unwrap();
        assert_eq!(signed.entries.len(), 1);
        let key = broker_key(&home.config.data_dir).unwrap().public_key();
        known = known.follow(&signed, HOME, AWAY, &key).unwrap().0;
        totals.push(known.total_ncu);
        assert_eq!(home.account(AWAY).0, known, "from the first entry on");
    }
    assert_eq!(totals, [1.0, 1.0, 2.0]);
    assert_eq!(home.outcomes(AWAY), ["paid 1", "refuted by 2", "paid 1"]);
    // There is nothing after the last entry, no matter what number they name.
    for after in [3, 4, u64::MAX] {
        assert!(
            home.broker
                .account_for(AWAY, after)
                .unwrap()
                .entries
                .is_empty()
        );
    }
    assert!(home.broker.account_for("guild.unknown.example", 0).is_err());
    // The broker still knows about the case as well.
    assert_eq!((home.open_cases(), home.passed_ncu()), (1, 2.0));
    assert!(home.try_lend(&eve(), t0()).is_err());
}

// ---- How often (RFC-0008 §5.2) ----------------------------------------------

/// A Guild in which nobody runs out of credit, and a peer that has earned this much under
/// audits.
fn guild_that_trusts(passed_ncu: f64) -> Home {
    let home = guild_with(4, |config| {
        config.policy.overdraft_limit_ncu = -1_000.0;
        config.peers[0].max_open_shards = 100;
    });
    home.trust(AWAY, passed_ncu);
    home
}

impl Home {
    fn trust(&self, peer: &str, passed_ncu: f64) {
        let insert = "INSERT INTO peers (domain, passed_ncu) VALUES (?1, ?2)";
        let inserted = self.db().execute(insert, (peer, passed_ncu));
        assert_eq!(inserted.unwrap(), 1);
    }

    /// From now on, the dice want every result to be audited, or none.
    fn roll(&self, audits: bool) {
        self.audits.store(audits, Ordering::Relaxed);
    }

    fn passed_ncu(&self) -> f64 {
        self.read("SELECT COALESCE(SUM(passed_ncu), 0.0) FROM peers")
    }

    fn open_cases(&self) -> u32 {
        self.broker.peer_case_file(AWAY).unwrap().open_cases
    }

    /// Two members say the same about a text.
    fn agree(&self, output: &str, scores: &[f64]) {
        for member in &self.members[..2] {
            self.score(member, output, scores);
        }
    }

    /// Let somebody hand in a text that the model did not write, and members find out.
    fn cheat(&self, worker: &Node) {
        let output = self.write(worker);
        self.agree(&output, &ODD);
    }
}

#[test]
fn a_peer_is_audited_until_it_has_earned_fifty_times_the_price() {
    let home = guild_with(4, |config| config.policy.overdraft_limit_ncu = -1_000.0);
    home.submit(&manifest("job", 52));
    home.roll(false);
    for text in 0..50 {
        assert_eq!(home.passed_ncu(), f64::from(text));
        let output = home.write(&bob());
        assert_eq!(home.shards()[..2], [text, text], "nobody has looked at it");
        home.agree(&output, &FITTING);
    }
    // The dice decide now.
    home.write(&bob());
    assert_eq!(home.shards()[..2], [51, 50]);
    assert_eq!(home.passed_ncu(), 50.0, "it earns nothing without an audit");
    home.roll(true);
    home.write(&bob());
    assert_eq!(home.shards()[..2], [51, 50]);
    assert_eq!(home.outcomes(AWAY), ["paid 1"; 51]);

    // Another peer starts from the beginning.
    home.roll(false);
    home.submit(&manifest("next", 1));
    home.write(&zoe());
    assert_eq!(home.outcomes(THIRD), [""; 0]);
}

#[test]
fn a_cancellation_does_not_tell_a_trusted_peer_that_nobody_will_look() {
    for audits in [true, false] {
        let home = guild_that_trusts(1_000.0);
        let job = home.submit(&manifest("job", 1));
        let lease = home.lend(&bob(), t0()).unwrap();
        home.cancel(&job, t0());
        home.roll(audits);
        home.finish(&bob(), &lease, t0());
        assert_eq!(home.is_closed(), !audits);
    }
}

#[test]
fn cheap_texts_earn_no_trust_for_expensive_ones() {
    for (price, is_audited) in [("1.0", false), ("1.1", true)] {
        let home = guild_that_trusts(50.0);
        home.submit(&manifest("job", 1).replace("shard = 1.0", &format!("shard = {price}")));
        home.roll(false);
        home.write(&bob());
        assert_eq!(home.shards()[0], u32::from(!is_audited), "{price}");
    }
}

#[test]
fn only_a_text_with_two_scores_earns_trust() {
    // One member says that it fits, or two say so about the text of somebody else.
    let home = guild(4);
    home.submit(&manifest("job", 1));
    let output = home.write(&bob());
    home.score(&home.members[0], &output, &FITTING);
    home.broker.tick(t0() + day()).unwrap();
    assert_eq!(home.outcomes(AWAY), ["paid 1"]);
    assert_eq!(home.passed_ncu(), 0.0);

    let home = guild(4);
    home.submit(&manifest("job", 1));
    let output = home.write(&home.members[0]);
    home.score(&bob(), &output, &FITTING);
    home.score(&home.members[1], &output, &FITTING);
    assert_eq!(home.outcomes(AWAY), ["paid 1"]);
    assert_eq!(home.passed_ncu(), 0.0);
}

#[test]
fn a_member_with_a_case_is_still_audited_and_one_without_is_not() {
    for has_case in [true, false] {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        home.roll(false);
        if has_case {
            home.open_case(&home.members[0]);
        }
        home.write(&home.members[0]);
        assert_eq!(home.shards()[0], u32::from(!has_case));
    }
}

// ---- Cases (RFC-0008 §5.2) --------------------------------------------------

#[test]
fn a_worker_who_was_wrong_gets_no_more_work_and_their_guild_is_audited() {
    let home = guild_that_trusts(1_000.0);
    home.submit(&manifest("job", 9));
    // She has two leases when others find out about the first text.
    let first = home.write(&eve());
    let second = home.lend(&eve(), t0()).unwrap();
    home.agree(&first, &ODD);
    assert_eq!(home.open_cases(), 1);
    let asked = [eve(), node("Eve", AWAY, 21), node("eve", AWAY, 31)];
    for worker in &asked {
        let refused = refusal(home.try_lend(worker, t0()));
        assert!(refused.contains("our operator has to look"), "{refused}");
    }
    // Another Guild vouches for somebody else under that name.
    assert!(home.lend(&node("eve", THIRD, 41), t0()).is_some());

    // What she still has is one matter with the first.
    let output = home.finish(&eve(), &second, t0());
    home.agree(&output, &ODD);
    assert_eq!(home.open_cases(), 1);

    // The dice do not help the others any more.
    home.roll(false);
    let output = home.write(&bob());
    assert_eq!(home.shards()[0], 0);
    home.agree(&output, &FITTING);
    assert_eq!(home.shards()[..2], [1, 1]);
    // Nor does good work.
    home.write(&bob());
    assert_eq!(home.shards()[0], 1);
}

#[test]
fn a_peer_with_a_case_leaves_a_shard_that_nobody_looked_at_to_others() {
    for has_case in [true, false] {
        let home = guild(4);
        home.submit(&manifest("job", 2));
        let output = home.write(&eve());
        home.agree(&output, if has_case { &ODD } else { &FITTING });
        assert_eq!(home.open_cases(), u32::from(has_case));
        // Either way, nobody from there gets the first shard any more.
        home.write(&bob());
        let later = t0() + day();
        home.broker.tick(later).unwrap();
        home.stay_awake(later);
        assert_eq!(home.outcomes(AWAY)[1], UNSEEN);
        let file = home.broker.peer_case_file(AWAY).unwrap();
        assert_eq!(
            file.lost.len(),
            usize::from(has_case),
            "nobody contradicted him"
        );
        assert_eq!(home.lend(&bob(), later).is_some(), !has_case);
    }
}

#[test]
fn a_scorer_who_is_outvoted_has_a_case() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    let output = home.write(&home.members[0]);
    home.score(&eve(), &output, &MADE_UP);
    home.score(&home.members[1], &output, &FITTING);
    assert_eq!(home.open_cases(), 0);
    home.score(&home.members[2], &output, &FITTING);
    let file = home.broker.peer_case_file(AWAY).unwrap();
    assert_eq!(file.workers, [("github:eve".to_string(), t0())]);
    let [verdict] = &file.lost[..] else {
        panic!("{file:?}");
    };
    assert!(verdict.scored);
    assert_eq!(verdict.worker_id, eve().id());
}

#[test]
fn a_case_counts_only_for_the_guild_of_the_worker() {
    for (cheat, others) in [(eve(), THIRD), (zoe(), AWAY)] {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        home.cheat(&cheat);
        let open_cases = [&cheat.identity.guild_domain, others]
            .map(|domain| home.broker.peer_case_file(domain).unwrap().open_cases);
        assert_eq!(open_cases, [1, 0]);
    }
}

#[test]
fn three_cases_stop_a_peer_and_drop_what_nobody_has_looked_at() {
    let home = guild_with(4, |config| config.policy.overdraft_limit_ncu = -1_000.0);
    home.submit(&manifest("job", 9));
    let [w1, w2, w3] = [31, 32, 33].map(|seed| node(&format!("w{seed}"), AWAY, seed));
    home.cheat(&w1);
    home.cheat(&w2);
    assert_eq!(home.open_cases(), 2);

    let begun = home.write(&bob());
    let looking = home.lease(&home.members[2], t0()).unwrap();
    let wrong = home.write(&w3);
    home.write(&bob());
    let running = home.lend(&eve(), t0()).unwrap();
    home.agree(&wrong, &ODD);
    assert_eq!(home.open_cases(), 3);
    let end = "there are too many open cases";
    let refuted = "refuted by 2";
    assert_eq!(home.outcomes(AWAY), [refuted, refuted, refuted, end]);
    for worker in [bob(), eve(), node("new", AWAY, 34)] {
        let refused = refusal(home.try_lend(&worker, t0()));
        assert!(refused.contains("too many results"), "{refused}");
    }
    assert!(home.lend(&zoe(), t0()).is_some(), "another peer goes on");

    // Somebody has begun with one text, and eve had a lease. That ends as it would have.
    home.hand_in(&home.members[2], &looking, &begun, &FITTING);
    home.score(&home.members[3], &begun, &FITTING);
    let output = home.finish(&eve(), &running, t0());
    home.agree(&output, &FITTING);
    assert_eq!(home.outcomes(AWAY)[4..], ["paid 1", "paid 1"]);
    // A member writes what was dropped.
    let lease = home.lease(&home.members[3], t0()).unwrap();
    assert_eq!(lease.output_to_score, None);
}

#[test]
fn a_case_goes_on_until_the_operator_closes_it() {
    let home = guild_that_trusts(1_000.0);
    home.submit(&manifest("job", 5));
    home.cheat(&eve());
    home.broker.tick(t0() + day() * 90).unwrap();
    assert_eq!(home.open_cases(), 1);
    assert_eq!(home.passed_ncu(), 1_000.0);
    for (domain, handle) in [(AWAY, "github:bob"), (THIRD, "github:eve")] {
        let nothing = home.broker.close_peer_case(domain, handle);
        assert!(matches!(nothing, Err(BrokerError::NotFound(_))));
    }
    assert_eq!(home.passed_ncu(), 1_000.0);

    home.broker.close_peer_case(AWAY, "github:Eve").unwrap();
    assert_eq!(home.passed_ncu(), 0.0);
    let file = home.broker.peer_case_file(AWAY).unwrap();
    assert_eq!((file.open_cases, file.workers.len()), (0, 0));
    assert_eq!(file.lost.len(), 1, "closing a case does not forget it");
    // She gets work, and her Guild starts from the beginning.
    home.roll(false);
    let lease = home.lend(&eve(), t0()).unwrap();
    assert_eq!(lease.output_to_score, None);
    let output = home.write(&bob());
    assert_eq!(home.shards()[0], 0);
    home.agree(&output, &FITTING);
    assert_eq!(home.passed_ncu(), 1.0);

    let nobody = home.broker.peer_case_file("guild.nowhere.example");
    assert!(matches!(nobody, Err(BrokerError::NotFound(_))));
    // The operator can still look at it after the end of the peering.
    let mut config = home.config.clone();
    config.peers.clear();
    let file = open(&config).peer_case_file(AWAY).unwrap();
    assert_eq!(file.lost.len(), 1);
}

/// Run `hearthd peer` and return what it prints, and whether it succeeded.
fn hearthd_peer(home: &Home, args: &[&str]) -> (String, bool) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hearthd"));
    let config = home.dir.path().join("guild.toml");
    let output = command.arg("peer").args(args).arg("--config").arg(config);
    let output = output.output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    (String::from_utf8(text).unwrap(), output.status.success())
}

#[test]
fn an_operator_looks_at_a_case_and_closes_it() {
    let home = guild(4);
    let job = home.submit(&manifest("job", 3));
    home.cheat(&eve());
    let output = home.write(&bob());
    home.score(&home.members[2], &output, &ODD);
    home.broker.tick(t0() + day()).unwrap();
    let (text, success) = hearthd_peer(&home, &["cases", AWAY]);
    assert!(success, "{text}");
    let writer = eve().id();
    for part in [
        format!("{AWAY}  open_cases=1"),
        "open since 2026-12-25 00:00: github:eve".to_string(),
        format!("job {job} shard 0: others contradict the result"),
        format!("job {job} shard 1: no verdict, but members contradict the result"),
        format!("by {writer}"),
    ] {
        assert!(text.contains(&part), "{part}: {text}");
    }
    assert!(!hearthd_peer(&home, &["cases", "guild.nowhere.example"]).1);

    let close = ["close-case", AWAY, "github:eve"];
    let (text, success) = hearthd_peer(&home, &close);
    assert!(success && text.contains(&writer), "{text}");
    assert!(home.lend(&eve(), t0()).is_some());
    let (text, success) = hearthd_peer(&home, &close);
    assert!(!success && text.contains("unknown case"), "{text}");
}

#[test]
fn what_counts_without_an_audit_is_doubtful_after_a_case() {
    let home = guild_that_trusts(1_000.0);
    home.trust(THIRD, 1_000.0);
    let namesake = node("bob", THIRD, 50);
    home.submit(&manifest("job", 6));
    home.roll(false);
    for writer in [&bob(), &node("Bob", AWAY, 20), &eve(), &namesake] {
        home.write(writer);
    }
    home.roll(true);
    let output = home.write(&bob());
    home.agree(&output, &FITTING);
    let doubtful = || home.broker.jobs().unwrap()[0].shards.doubtful;
    assert_eq!((home.shards()[..2].to_vec(), doubtful()), (vec![5, 1], 0));
    let file = || home.broker.peer_case_file(AWAY).unwrap();
    assert_eq!(file().unaudited.len(), 1);
    assert_eq!(file().unaudited[0].1, 3);

    // Two are from him. Nobody has contradicted eve, and others looked at the last one.
    home.cheat(&bob());
    assert_eq!(doubtful(), 2);
    // An operator who has looked at them may close the case, but they are what they are.
    home.broker.close_peer_case(AWAY, "github:bob").unwrap();
    assert_eq!(doubtful(), 2);
}

#[test]
fn a_text_that_was_dropped_makes_nobody_elses_doubtful() {
    let home = guild(4);
    home.submit(&manifest("first", 1));
    home.write(&eve());
    let later = t0() + day();
    home.broker.tick(later).unwrap();
    home.stay_awake(later);
    home.roll(false);
    home.write_at(&home.members[0], later);
    assert_eq!(home.shards(), [1, 0, 0, 0]);

    home.submit(&manifest("second", 1));
    let (_, output) = home.write_at(&eve(), later);
    for member in &home.members[..2] {
        home.score_at(member, &output, &ODD, later);
    }
    assert_eq!(home.open_cases(), 1);
    assert_eq!(home.read::<u32>("SELECT SUM(doubtful) FROM shards"), 0);
}

#[test]
fn one_score_does_not_clear_the_text_of_a_worker_with_a_case() {
    for has_case in [true, false] {
        let home = guild(4);
        home.submit(&manifest("job", 2));
        let [first, second] = [0; 2].map(|_| home.lend(&eve(), t0()).unwrap());
        let output = home.finish(&eve(), &first, t0());
        home.agree(&output, if has_case { &ODD } else { &FITTING });
        let output = home.finish(&eve(), &second, t0());
        home.score(&home.members[2], &output, &FITTING);
        home.broker.tick(t0() + day()).unwrap();
        let shards = &home.broker.jobs().unwrap()[0].shards;
        assert_eq!(shards.verified - shards.audited, 1);
        assert_eq!(shards.doubtful, u32::from(has_case));
    }
}

/// Hand in five texts that the dice let pass, while members still look at the first.
fn guild_with_a_queue() -> (Home, String) {
    let home = guild_that_trusts(1_000.0);
    home.submit(&manifest("job", 6));
    let first = home.write(&bob());
    home.roll(false);
    for _ in 0..5 {
        home.write(&eve());
    }
    assert_eq!(home.shards(), [0, 0, 0, 6], "results count in order");
    assert_eq!(home.under_audit(), 1);
    (home, first)
}

impl Home {
    fn under_audit(&self) -> u32 {
        self.read("SELECT COUNT(*) FROM shards WHERE phase IN ('audit', 'tie_break')")
    }
}

#[test]
fn a_peer_cannot_hand_in_everything_before_the_first_verdict() {
    let (home, first) = guild_with_a_queue();
    home.agree(&first, &FITTING);
    assert_eq!(home.shards(), [6, 1, 0, 0]);

    // If the first text is wrong, members look at the others as well.
    let (home, first) = guild_with_a_queue();
    home.agree(&first, &ODD);
    assert_eq!(home.shards(), [0, 0, 0, 6]);
    assert_eq!(home.under_audit(), 5);

    // Two peers do not wait for each other.
    let (home, _) = guild_with_a_queue();
    home.trust(THIRD, 1_000.0);
    home.submit(&manifest("next", 1));
    home.write(&zoe());
    assert_eq!(home.outcomes(THIRD), ["paid 1"]);
}

#[test]
fn a_peer_gains_nothing_if_an_accomplice_ends_the_first_audit() {
    let (home, first) = guild_with_a_queue();
    let [accomplice, m2, m3, _] = &home.members;
    home.score(accomplice, &first, &FITTING);
    home.score(m2, &first, &ODD);
    home.score(m3, &first, &MADE_UP);
    assert_eq!(home.open_cases(), 0, "nobody can say who is right");
    assert_eq!(home.shards(), [0, 0, 0, 6]);
    assert_eq!(home.under_audit(), 5);

    // If nobody says anything, it was the dice that decided about the others.
    let (home, _) = guild_with_a_queue();
    home.broker.tick(t0() + day()).unwrap();
    assert_eq!(home.outcomes(AWAY)[0], UNSEEN);
    assert_eq!(home.shards(), [5, 0, 0, 1]);
}

#[test]
fn a_text_that_counts_does_not_hide_one_that_was_contradicted() {
    let home = guild_that_trusts(1_000.0);
    home.submit(&manifest("job", 3));
    let audited = [home.write(&bob()), home.write(&bob())];
    home.roll(false);
    home.write(&eve());
    // Nobody else comes, so both windows end at once.
    home.score(&home.members[0], &audited[0], &ODD);
    home.score(&home.members[0], &audited[1], &FITTING);
    home.broker.tick(t0() + day()).unwrap();
    assert_eq!(home.outcomes(AWAY)[..2], [DISPUTED, "paid 1"]);
    assert_eq!(home.shards(), [1, 0, 0, 2]);
    assert_eq!(home.under_audit(), 1);
}
