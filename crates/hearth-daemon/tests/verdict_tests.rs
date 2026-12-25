//! What a broker makes of the texts and scores of peers (RFC-0008 §5 and §6.1), with
//! injected time and dice.

mod home;

use chrono::Duration;
use hearth_core::{AccountEntry, GuildAccount, LeaseOutcome, fits_model};
use hearth_daemon::broker_key;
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
    assert!(home.lend(&bob(), t0()).is_none());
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

#[test]
fn somebody_who_joins_later_does_not_judge_their_own_text() {
    // Bob writes for his Guild and becomes a member of this one, or somebody else does.
    for (joins, is_accepted) in [
        (node("Bob", HOME, 30), false),
        (node("carol", HOME, 30), true),
    ] {
        let home = guild(3);
        home.submit(&manifest("job", 1));
        let output = home.write(&bob());
        home.broker
            .add_member(joins.identity.clone(), t0())
            .unwrap();
        home.score(&joins, &output, &FITTING);
        home.broker.tick(t0() + day()).unwrap();
        let expected = if is_accepted { "paid 1" } else { UNSEEN };
        assert_eq!(home.outcomes(AWAY), [expected]);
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
    for scores in [&FITTING, &ODD, &FITTING] {
        let output = home.write(&bob());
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
}
