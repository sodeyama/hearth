//! Which shards a broker lends to a peer (RFC-0008 §4.1), with injected time.

mod home;

use chrono::Duration;
use hearth_client::api::{Lease, LeaseRequest, MAX_OUTPUT_BYTES, PeerLeaseRequest};
use hearth_client::auth::sha256_hex;
use hearth_core::WorkloadPrimitive;
use hearth_daemon::{BrokerPolicy, GuildConfig};
use home::*;
use rusqlite::Connection;

// ---- What a peer gets -------------------------------------------------------

#[test]
fn a_peer_names_the_jobs_it_checked_and_the_highest_quote_it_accepts() {
    let home = guild_with(3, |config| config.policy.max_output_bytes = 1234);
    let first = home.submit(&manifest("first", 1));
    let second = home.submit(&manifest("second", 1));
    let send = |ask: &PeerLeaseRequest| {
        home.broker
            .request_lease_for_peer(AWAY, &signed(t0()), ask, t0())
    };
    let mut ask = ask_for(&bob(), vec![]);
    assert!(send(&ask).unwrap().is_none());
    ask.jobs = vec![second.clone(); 1_001];
    assert!(refusal(send(&ask)).contains("1000"));
    ask.jobs.pop();
    ask.rules += 1;
    assert!(refusal(send(&ask)).contains("rules"));
    ask.rules -= 1;
    ask.max_quoted_ncu = f64::NAN;
    assert!(refusal(send(&ask)).contains("finite"));
    ask.max_quoted_ncu = 0.99;
    assert!(send(&ask).unwrap().is_none());
    assert_eq!(home.reserved(), 0.0);
    ask.max_quoted_ncu = 1.0;
    let lease = send(&ask).unwrap().unwrap();
    assert_eq!(lease.job_id, second);
    assert_eq!(lease.max_output_bytes, 1234);
    assert!(send(&ask).unwrap().is_none());
    ask.jobs = vec![first.clone()];
    assert_eq!(send(&ask).unwrap().unwrap().job_id, first);

    // A lease in a saved answer may predate this field.
    let mut old = serde_json::to_value(lease).unwrap();
    old.as_object_mut().unwrap().remove("max_output_bytes");
    let lease: Lease = serde_json::from_value(old).unwrap();
    assert_eq!(lease.max_output_bytes, MAX_OUTPUT_BYTES);
}

#[test]
fn the_limit_applies_to_the_price_of_scoring() {
    let home = guild(4);
    let job = manifest("large", 128).replace("shard_size = 1", "shard_size = 128");
    let id = home.submit(&job);
    let mut ask = ask_for(&bob(), vec![id]);
    let send = |ask: &PeerLeaseRequest| {
        home.broker
            .request_lease_for_peer(AWAY, &signed(t0()), ask, t0())
            .unwrap()
    };
    ask.max_quoted_ncu = 0.75;
    assert!(send(&ask).is_none());
    let output: String = (0..128).map(|i| text(i, "")).collect();
    let writer = &home.members[0];
    let lease = home.lease(writer, t0()).unwrap();
    home.broker
        .store_output(&writer.id(), &lease.lease_id, output.as_bytes(), t0())
        .unwrap();
    home.hand_in(writer, &lease, &output, &[]);
    ask.max_quoted_ncu = 0.74;
    assert!(send(&ask).is_none());
    ask.max_quoted_ncu = 0.75;
    let score = send(&ask).unwrap();
    assert_eq!(score.completions_to_score.len(), 128);
    assert_eq!(score.quoted_ncu, 0.75);
}

#[test]
fn a_lease_says_who_works_and_for_whom_it_counts() {
    let home = guild(3);
    let job = home.submit(&manifest("job", 2));
    let lease = home.lend(&bob(), t0()).unwrap();
    assert_eq!((lease.job_id, lease.shard_index), (job, 0));
    assert_eq!((lease.output_to_score, lease.quoted_ncu), (None, 1.0));
    // The shard, and an audit that will be needed.
    assert_eq!(home.reserved(), 3.0);

    let (worker, holder, key): (String, String, Option<String>) = home
        .db()
        .query_row(
            "SELECT worker_id, holder, worker_key FROM leases",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!((worker, holder.as_str()), (bob().id(), AWAY));
    assert_eq!(key, Some(bob().identity.public_key));
    // Without the key, nobody could check a receipt. With it, this is not a member.
    for change in ["worker_key = NULL", "holder = worker_id"] {
        let change = format!("UPDATE leases SET {change}");
        let err = home.db().execute(&change, []).unwrap_err().to_string();
        assert!(err.contains("CHECK"), "{err}");
    }
    // Nobody at home vouches for this worker.
    assert_eq!(home.read::<u32>("SELECT COUNT(*) FROM members"), 5);
}

#[test]
fn nobody_gets_what_they_cannot_run() {
    let with = |vram_gb, runtime: &str, primitive| LeaseRequest {
        runtimes: vec![runtime.to_string()],
        vram_gb,
        primitives: vec![primitive],
    };
    for (offer, fits) in [
        (with(16, CUDA, WorkloadPrimitive::DataSynth), true),
        (with(15, CUDA, WorkloadPrimitive::DataSynth), false),
        (with(16, MLX, WorkloadPrimitive::DataSynth), false),
        (with(16, CUDA, WorkloadPrimitive::EvalShard), false),
    ] {
        let home = guild(3);
        let job = home.submit(&manifest("job", 2));
        let mut ask = ask_for(&bob(), vec![job]);
        ask.offer = offer.clone();
        let lent = home
            .broker
            .request_lease_for_peer(AWAY, &signed(t0()), &ask, t0());
        assert_eq!(lent.unwrap().is_some(), fits, "{offer:?}");
        let lease = home.lease_with(&home.members[0], &offer, t0());
        assert_eq!(lease.is_some(), fits, "{offer:?}");
    }
}

#[test]
fn a_job_stays_at_home_unless_its_manifest_says_otherwise() {
    let home = guild(3);
    home.submit(&manifest("job", 1).replace("peers = true", ""));
    assert!(home.lend(&bob(), t0()).is_none());
    assert!(home.lease(&home.members[0], t0()).is_some());
    let shared = home.submit(&manifest("shared", 1));
    assert_eq!(home.lend(&bob(), t0()).unwrap().job_id, shared);
}

#[test]
fn nothing_of_a_cancelled_job_is_lent() {
    for is_cancelled in [false, true] {
        let home = guild(4);
        // Others still look at a text from somebody with a case after a cancellation.
        home.open_case(&home.members[0]);
        let job = home.submit(&manifest("job", 1));
        home.write(&home.members[0]);
        if is_cancelled {
            let request = signed(t0());
            let cancel = home
                .broker
                .cancel_job(&home.alice.id(), &job, &request, t0());
            assert_eq!(cancel.unwrap().closed_at, None);
        }
        assert_eq!(home.lend(&bob(), t0()).is_some(), !is_cancelled);
        assert_eq!(home.lease(&home.members[1], t0()).is_some(), is_cancelled);
    }
}

#[test]
fn only_a_known_guild_gets_work_for_somebody_with_a_name() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    let stranger = node("bob", "guild.nobody.example", 20);
    assert_eq!(refusal(home.try_lend(&stranger, t0())), "unknown peer");
    // Our own members ask for themselves.
    let own = node("bob", HOME, 20);
    assert_eq!(refusal(home.try_lend(&own, t0())), "unknown peer");
    let mut nameless = bob();
    nameless.identity.handle = "bob".to_string();
    assert!(refusal(home.try_lend(&nameless, t0())).contains("bob"));
    let mut keyless = bob();
    keyless.identity.public_key = "ed25519:00".to_string();
    assert!(refusal(home.try_lend(&keyless, t0())).contains("key"));
    assert!(home.lend(&bob(), t0()).is_some());
}

// ---- Enough members to check it (point 3) -----------------------------------

#[test]
fn a_peer_gets_work_only_if_three_members_can_check_it() {
    for awake in 0..=4 {
        let home = guild(awake);
        // Whoever pays for the work does not score it.
        assert!(home.lease(&home.alice, t0()).is_none());
        home.submit(&manifest("job", 1));
        assert_eq!(home.lend(&bob(), t0()).is_some(), awake >= 3, "{awake}");
    }
}

#[test]
fn members_count_if_they_could_score_this_job() {
    let other = LeaseRequest {
        primitives: vec![WorkloadPrimitive::EvalShard],
        ..offer()
    };
    let mixed = LeaseRequest {
        primitives: vec![WorkloadPrimitive::EvalShard, WorkloadPrimitive::DataSynth],
        ..offer()
    };
    let foreign = LeaseRequest {
        runtimes: vec![MLX.to_string()],
        ..offer()
    };
    let small = |vram_gb| LeaseRequest { vram_gb, ..offer() };
    for (third, counts) in [
        (offer(), true),
        (mixed, true),
        (other, false),
        (foreign, false),
        (small(16), true),
        (small(15), false),
    ] {
        let home = guild(2);
        assert!(home.lease_with(&home.members[2], &third, t0()).is_none());
        home.submit(&manifest("job", 1));
        assert_eq!(home.lend(&bob(), t0()).is_some(), counts, "{third:?}");
    }
}

#[test]
fn two_machines_do_not_add_up_to_one_that_can_score() {
    let home = guild(2);
    let m3 = &home.members[2];
    let small = LeaseRequest {
        vram_gb: 8,
        ..offer()
    };
    let foreign = LeaseRequest {
        runtimes: vec![MLX.to_string()],
        ..offer()
    };
    assert!(home.lease_with(m3, &small, t0()).is_none());
    assert!(home.lease_with(m3, &foreign, t0()).is_none());
    home.submit(&manifest("job", 1));
    assert!(home.lend(&bob(), t0()).is_none());
}

#[test]
fn whoever_offers_both_runtimes_of_a_job_is_one_member() {
    let both = format!("runtimes = [\"{CUDA}\", \"{MLX}\"]");
    let manifest = manifest("job", 1).replace(&format!("runtimes = [\"{CUDA}\"]"), &both);
    let ask = |member: &Node, runtime: &str, home: &Home| {
        let offer = LeaseRequest {
            runtimes: vec![runtime.to_string()],
            ..offer()
        };
        assert!(home.lease_with(member, &offer, t0()).is_none());
    };
    for (third, is_approved, is_lent) in [
        (None, true, false),
        (Some(CUDA), true, true),
        (Some(MLX), true, true),
        // The Guild has dropped the runtime since the member offered it.
        (Some(MLX), false, false),
        (Some(CUDA), false, true),
    ] {
        let mut home = guild(2);
        if let Some(runtime) = third {
            ask(&home.members[2], runtime, &home);
        }
        home.submit(&manifest);
        if !is_approved {
            home.config.approved_runtimes.retain(|name| name != MLX);
            home.broker = open(&home.config);
        }
        let lease = home.lend(&bob(), t0());
        assert_eq!(lease.is_some(), is_lent, "{third:?} {is_approved}");
    }
}

#[test]
fn a_small_machine_does_not_hide_a_large_one_for_a_day() {
    let home = guild(2);
    let m3 = &home.members[2];
    let ask = |vram_gb, hours| {
        let offer = LeaseRequest { vram_gb, ..offer() };
        let lease = home.lease_with(m3, &offer, t0() + Duration::hours(hours));
        assert!(lease.is_none());
    };
    let is_lent = |hours| {
        let now = t0() + Duration::hours(hours);
        for member in &home.members[..2] {
            assert!(home.lease_with(member, &offer(), now).is_none());
        }
        let job = home.submit(&manifest(&format!("job {hours}"), 1));
        let lease = home.lend(&bob(), now);
        if let Some(lease) = &lease {
            home.give_up(AWAY, lease, now);
        }
        home.cancel(&job, now);
        lease.is_some()
    };
    ask(8, 0);
    assert!(!is_lent(0));
    ask(24, 1);
    ask(8, 2);
    assert!(is_lent(3));
    ask(8, 24);
    assert!(is_lent(24));
    // The large one has not asked for a day, and the small one goes on.
    ask(8, 25);
    assert!(!is_lent(25));
    // Asking again is enough.
    ask(16, 26);
    ask(16, 40);
    assert!(is_lent(60));
}

#[test]
fn whoever_makes_up_offers_only_hides_their_own() {
    let home = guild(3);
    let [m1, .., m4] = &home.members;
    for vram_gb in 0..200 {
        // Neither of these makes one offer look like many.
        let runtimes = vec![CUDA.to_string(); vram_gb as usize];
        let strange = [vec![format!("unknown {vram_gb}")], runtimes].concat();
        let offer = LeaseRequest {
            runtimes: strange,
            vram_gb,
            primitives: vec![WorkloadPrimitive::EvalShard; vram_gb as usize],
        };
        assert!(home.lease_with(m4, &offer, t0()).is_none());
    }
    let rows = |member: &Node| -> u32 {
        let count = "SELECT COUNT(*) FROM offers WHERE member_id = ?1";
        let count = home.db().query_row(count, [member.id()], |row| row.get(0));
        count.unwrap()
    };
    // Two runtimes and four primitives, or one of each.
    assert_eq!((rows(m1), rows(m4)), (8, 1));
    home.submit(&manifest("job", 1));
    assert!(home.lend(&bob(), t0()).is_some(), "the others still count");
}

#[test]
fn an_offer_from_the_future_does_not_count() {
    // The clock of the broker was wrong for a while.
    let home = sleeping_guild(|_| ());
    for member in &home.members {
        let wrong = t0() + Duration::days(400);
        assert!(home.lease(member, wrong).is_none());
    }
    home.submit(&manifest("job", 1));
    for (index, member) in home.members[..3].iter().enumerate() {
        assert!(home.lend(&bob(), t0()).is_none(), "{index}");
        let small = LeaseRequest {
            vram_gb: 16,
            ..offer()
        };
        let lease = home.lease_with(member, &small, t0()).unwrap();
        home.give_up(&member.id(), &lease, t0());
    }
    assert!(home.lend(&bob(), t0()).is_some());
}

#[test]
fn members_count_if_they_could_still_score_this_shard() {
    for (state, scoring, could) in [
        ("outvoted", false, false),
        ("outvoted", true, false),
        ("released", true, false),
        ("lapsed", true, false),
        // Their score of an earlier text did not count.
        ("unpaid", true, true),
        // They wrote a text that did not count, or gave up writing one.
        ("unpaid", false, true),
        ("released", false, true),
        ("lapsed", false, true),
        // They found that somebody else was wrong.
        ("paid", true, true),
    ] {
        let with_past = |awake, members: usize| {
            let home = guild(awake);
            let job = home.submit(&manifest("job", 2));
            for member in &home.members[..members] {
                // Twice the same is not two members.
                for _ in 0..2 {
                    home.past(&member.id(), (&job, 0), state, scoring, t0());
                }
            }
            home
        };
        let what = format!("{state} {scoring}");
        for (awake, members, enough) in [(3, 1, could), (4, 1, true), (4, 2, could)] {
            let lease = with_past(awake, members).lend(&bob(), t0()).unwrap();
            // The other shard is as good as new.
            assert_eq!(lease.shard_index, u32::from(!enough), "{what}");
        }
        // Somebody who does not count anyway makes no difference.
        let home = guild(3);
        let job = home.submit(&manifest("job", 2));
        home.past(&home.members[3].id(), (&job, 0), state, scoring, t0());
        assert_eq!(home.lend(&bob(), t0()).unwrap().shard_index, 0, "{what}");

        // The broker would really ask them, or not.
        let home = with_past(3, 1);
        home.write(&home.members[3]);
        let lease = home.lease(&home.members[0], t0()).unwrap();
        assert_eq!(lease.output_to_score.is_some(), could, "{what}");
    }
}

#[test]
fn members_count_for_a_day_after_they_asked() {
    for (hours, counts) in [(23, true), (24, false)] {
        let home = guild(3);
        home.submit(&manifest("job", 1));
        let later = t0() + Duration::hours(hours);
        assert_eq!(home.lend(&bob(), later).is_some(), counts);
    }
    // A copy of what they sent does not make them look awake.
    let home = guild(2);
    let m3 = &home.members[2];
    let ask = signed(t0());
    let send = |now| {
        let answer = home.broker.request_lease(&m3.id(), &ask, &offer(), now);
        answer.map(|lease| lease.is_some())
    };
    assert!(!send(t0()).unwrap());
    let later = t0() + Duration::hours(20);
    for member in &home.members[..2] {
        assert!(home.lease(member, later).is_none());
    }
    home.submit(&manifest("job", 1));
    assert!(send(later).is_err());
    assert!(home.lend(&bob(), later + Duration::hours(5)).is_none());
}

#[test]
fn a_member_with_a_case_does_not_count() {
    for has_case in [false, true] {
        let home = guild(3);
        if has_case {
            home.open_case(&home.members[2]);
        }
        home.submit(&manifest("job", 1));
        assert_eq!(home.lend(&bob(), t0()).is_some(), !has_case);
    }
}

// ---- How much a peer holds (point 4) ----------------------------------------

#[test]
fn a_peer_holds_a_bounded_number_of_leases() {
    let limit = |config: &mut GuildConfig| config.peers[0].max_open_shards = 2;
    let home = guild_with(4, limit);
    let job = home.submit(&manifest("job", 5));
    // Texts and scores count alike, no matter which worker has them.
    home.write(&home.members[0]);
    let score = home.lend(&bob(), t0()).unwrap();
    assert!(score.output_to_score.is_some());
    assert_eq!(home.lend(&eve(), t0()).unwrap().output_to_score, None);
    for worker in [bob(), eve()] {
        assert_eq!(
            refusal(home.try_lend(&worker, t0())),
            "too many open shards"
        );
    }
    // Another peer has a limit of its own.
    assert!(home.lend(&zoe(), t0()).is_some());

    // A result that nobody has decided about still counts. One that is decided does not.
    let set = |state: &str| {
        let change = "UPDATE leases SET state = ?1 WHERE id = ?2";
        let changed = home.db().execute(change, [state, &score.lease_id]);
        assert_eq!(changed.unwrap(), 1);
    };
    set("submitted");
    assert_eq!(refusal(home.try_lend(&bob(), t0())), "too many open shards");
    set("paid");
    assert_eq!(home.lend(&bob(), t0()).unwrap().job_id, job);
}

#[test]
fn an_operator_sets_the_limit_separately_for_each_peer() {
    let home = guild(0);
    assert_eq!(home.config.peers[0].max_open_shards, 16);
    let path = home.dir.path().join("guild.toml");
    let text = std::fs::read_to_string(&path).unwrap() + "max_open_shards = 2\n";
    std::fs::write(&path, text).unwrap();
    let config = GuildConfig::load(&path).unwrap();
    assert_eq!(config.peers[0].max_open_shards, 16);
    assert_eq!(config.peers[1].max_open_shards, 2);
    assert!(!config.peers[1].closing);
}

// ---- Credit (point 5) -------------------------------------------------------

#[test]
fn a_requester_has_to_have_credit_for_the_audit_as_well() {
    // The escrow takes 0.5 NCU, the shard 1, and the audit 2.
    for (limit, is_enough) in [(-3.5, true), (-3.4, false)] {
        let home = guild_with(3, |config| {
            config.policy = BrokerPolicy {
                overdraft_limit_ncu: limit,
                ..BrokerPolicy::default()
            }
        });
        home.submit(&manifest("job", 1));
        assert_eq!(home.lend(&bob(), t0()).is_some(), is_enough);
        // At home, one audit may go beyond the limit.
        assert_eq!(home.lease(&home.members[0], t0()).is_some(), !is_enough);
        assert_eq!(home.reserved(), 3.0);
    }
}

#[test]
fn a_peer_needs_no_more_credit_to_score() {
    let home = guild_with(4, |config| config.policy.overdraft_limit_ncu = -1.6);
    home.submit(&manifest("job", 1));
    home.write(&home.members[0]);
    assert_eq!(home.reserved(), 3.0);
    assert!(home.lend(&bob(), t0()).unwrap().output_to_score.is_some());
    assert_eq!(home.reserved(), 3.0);
}

// ---- One name per person (point 6) ------------------------------------------

#[test]
fn members_work_under_their_own_name() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    // Alice could turn a debt here into credit there, or somebody could pass as her.
    for (name, seed) in [
        ("alice", 1),
        ("alice", 30),
        ("Alice", 30),
        ("other", 1),
        ("m1", 30),
    ] {
        let refused = refusal(home.try_lend(&node(name, AWAY, seed), t0()));
        assert!(refused.contains("under their own name"), "{refused}");
    }
    assert!(home.lend(&node("other", AWAY, 30), t0()).is_some());
}

// ---- Scores from a peer -----------------------------------------------------

#[test]
fn a_peer_gives_one_of_the_first_two_scores() {
    for scores in 0..=2 {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let output = home.write(&home.members[0]);
        let given = [FITTING, MADE_UP];
        for (member, scores) in home.members[1..].iter().zip(&given[..scores]) {
            home.score(member, &output, scores);
        }
        // A third score blames somebody, so it is up to a member.
        let lent = home.lend(&bob(), t0());
        assert_eq!(lent.is_some(), scores < 2, "{scores}");
        if let Some(lease) = lent {
            assert_eq!(lease.output_to_score, Some(sha256_hex(output.as_bytes())));
        } else {
            assert!(home.lease(&home.members[3], t0()).is_some());
        }
    }
}

#[test]
fn a_peer_scores_a_text_only_if_three_others_could() {
    // The first of four members writes. Who falls asleep, and is the text lent?
    for (asleep, is_lent) in [(None, true), (Some(3), false), (Some(0), true)] {
        // Whoever has scored it already is one of the three.
        for scores in 0..2 {
            let home = guild(4);
            home.submit(&manifest("job", 2));
            let output = home.write(&home.members[0]);
            if scores > 0 {
                home.score(&home.members[1], &output, &FITTING);
            }
            if let Some(member) = asleep {
                let change = "DELETE FROM offers WHERE member_id = ?1";
                let member: &Node = &home.members[member];
                assert_ne!(home.db().execute(change, [member.id()]).unwrap(), 0);
            }
            let lease = home.lend(&bob(), t0()).unwrap();
            let expected = is_lent.then(|| sha256_hex(output.as_bytes()));
            assert_eq!(lease.output_to_score, expected, "{asleep:?} {scores}");
            // If it does not get the text, it can still write the other shard.
            assert_eq!(lease.shard_index, u32::from(!is_lent));
        }
    }
}

#[test]
fn a_peer_is_asked_once_whoever_works_for_it() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    home.write(&home.members[0]);
    let lease = home.lend(&bob(), t0()).unwrap();
    home.give_up(AWAY, &lease, t0());
    assert!(home.lend(&bob(), t0()).is_none());
    assert!(
        home.lend(&eve(), t0()).is_none(),
        "she is from the same Guild"
    );
    assert!(home.lend(&zoe(), t0()).is_some());
}

#[test]
fn whoever_read_a_dropped_text_for_a_peer_does_not_write_the_next_one() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    // Nobody looks at the text of somebody with an open case, so the shard starts over.
    home.open_case(&home.members[0]);
    home.write(&home.members[0]);
    let score = home.lend(&bob(), t0()).unwrap();
    assert!(score.output_to_score.is_some());
    home.give_up(AWAY, &score, t0());

    let later = t0() + Duration::hours(24);
    for member in &home.members[1..] {
        // They are awake, but do not write it either.
        let lease = home.lease(member, later).unwrap();
        assert_eq!(lease.output_to_score, None, "it starts over");
        home.give_up(&member.id(), &lease, later);
    }
    assert!(home.lend(&bob(), later).is_none());
    assert!(home.lend(&eve(), later).is_none(), "he could have told her");
    let lease = home.lend(&zoe(), later).unwrap();
    assert_eq!(lease.output_to_score, None);
}

#[test]
fn a_peer_that_only_gives_up_texts_gets_no_more_for_a_day() {
    // The texts wait for three days.
    let patient = |config: &mut GuildConfig| config.policy.audit_window_hours = 72;
    let home = guild_with(4, patient);
    home.submit(&manifest("job", 8));
    for _ in 0..6 {
        home.write(&home.members[0]);
    }
    // They take turns. Each of them has only one try at a text.
    let ask = |worker: &Node, now| home.lend(worker, now).unwrap();
    for (minutes, worker) in [(0, bob()), (1, eve()), (2, node("new", AWAY, 23))] {
        let now = t0() + Duration::minutes(minutes);
        let lease = ask(&worker, now);
        assert!(lease.output_to_score.is_some());
        home.give_up(AWAY, &lease, now);
    }
    let later = t0() + Duration::hours(24);
    for now in [t0() + Duration::minutes(3), later - Duration::minutes(1)] {
        // They can still write, and others can still score.
        let lease = ask(&bob(), now);
        assert_eq!(lease.output_to_score, None);
        home.give_up(AWAY, &lease, now);
        let lease = ask(&zoe(), now);
        assert!(lease.output_to_score.is_some());
        home.give_up(THIRD, &lease, now);
    }
    // The first one was a day ago.
    home.stay_awake(later);
    assert!(ask(&bob(), later).output_to_score.is_some());
    // A member who does the same only loses their own chance.
    for _ in 0..5 {
        let lease = home.lease(&home.members[1], later).unwrap();
        assert!(lease.output_to_score.is_some());
        home.give_up(&home.members[1].id(), &lease, later);
    }
}

#[test]
fn a_requester_cannot_keep_a_peer_away_from_the_texts_of_others() {
    let home = guild(4);
    assert!(home.lease(&home.alice, t0()).is_none());
    let [writer, .., mallory] = &home.members;
    // Nobody can score these, whatever the manifest says.
    let trap = home.submit_for(mallory, &manifest("trap", 4));
    for _ in 0..4 {
        home.write(writer);
    }
    let next_text = || {
        let lease = home.lend(&bob(), t0())?;
        assert!(lease.output_to_score.is_some());
        home.give_up(AWAY, &lease, t0());
        Some(lease.job_id)
    };
    for _ in 0..3 {
        assert_eq!(next_text().as_ref(), Some(&trap));
    }
    assert_eq!(next_text(), None, "it has tried often enough");
    let honest = home.submit(&manifest("job", 1));
    home.write(writer);
    assert_eq!(next_text(), Some(honest));
}

#[test]
fn all_jobs_of_a_requester_count_together() {
    // The peer gives up one text in each of three jobs. Does it get one of the last job?
    for (makes_up, is_lent) in [(false, false), (true, true)] {
        let home = guild(4);
        for index in 0..4 {
            let job = home.submit(&manifest(&format!("job {index}"), 1));
            let state = if index < 3 { "released" } else { "paid" };
            if index < 3 || makes_up {
                home.past(AWAY, (&job, 0), state, true, t0());
            }
        }
        home.db()
            .execute("UPDATE jobs SET closed_at = 0", [])
            .unwrap();
        home.submit(&manifest("last", 1));
        home.write(&home.members[0]);
        assert_eq!(home.lend(&bob(), t0()).is_some(), is_lent);
    }
}

#[test]
fn every_requester_counts_alone() {
    // What the peer did with the texts of Alice and of somebody else, and whether it gets
    // the next one of Alice.
    for (of_alice, of_other, is_lent) in [
        (&["lapsed"; 2][..], &["lapsed"; 2][..], true),
        (&["lapsed"; 2], &["paid"; 2], true),
        (&["lapsed"; 3], &["paid"; 3], false),
    ] {
        let home = guild(4);
        let [writer, .., other] = &home.members;
        let theirs = home.submit_for(other, &manifest("theirs", 3));
        let hers = home.submit(&manifest("hers", 3));
        for (job, states) in [(&hers, of_alice), (&theirs, of_other)] {
            for (index, state) in (0..).zip(states) {
                home.past(AWAY, (job, index), state, true, t0());
            }
        }
        home.db()
            .execute("UPDATE jobs SET closed_at = 0", [])
            .unwrap();
        home.submit(&manifest("next", 1));
        home.write(writer);
        let lease = home.lend(&bob(), t0());
        assert_eq!(lease.is_some(), is_lent, "{of_alice:?} {of_other:?}");
    }
}

#[test]
fn a_peer_that_fails_now_and_then_still_gets_texts() {
    let given_up = ["released", "lapsed", "released"];
    for (others, is_lent) in [
        (&[][..], false),
        (&["submitted"], true),
        (&["paid"], true),
        // Nobody else came, or it was set aside.
        (&["unpaid"], true),
        // A lie does not make up for anything.
        (&["outvoted"], false),
        (&["paid", "lapsed"], false),
    ] {
        // Nor does it matter what a wrong clock says.
        for end in [t0(), t0() + Duration::days(400)] {
            let home = guild(4);
            let elsewhere = home.submit(&manifest("elsewhere", 5));
            home.submit(&manifest("job", 1));
            let states = given_up.iter().chain(others);
            for (index, state) in (0..).zip(states.clone()) {
                // It wrote these. That says nothing about scores.
                home.past(AWAY, (&elsewhere, index), state, false, t0());
            }
            home.cancel(&elsewhere, t0());
            home.write(&home.members[0]);
            for (index, state) in (0..).zip(states) {
                home.past(AWAY, (&elsewhere, index), state, true, end);
            }
            let is_lent = is_lent || end > t0();
            assert_eq!(home.lend(&bob(), t0()).is_some(), is_lent, "{others:?}");
        }
    }
}

// ---- Giving up (RFC-0002 §4) ------------------------------------------------

#[test]
fn workers_of_a_peer_give_up_as_one() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    for worker in [bob(), eve()] {
        let lease = home.lend(&worker, t0()).unwrap();
        home.give_up(AWAY, &lease, t0());
    }
    // Two attempts are enough for an hour, although each of them had only one.
    assert!(home.lend(&bob(), t0()).is_none());
    assert!(home.lend(&node("new", AWAY, 23), t0()).is_none());
    let lease = home.lend(&zoe(), t0()).unwrap();
    home.give_up(THIRD, &lease, t0());
    assert!(home.lease(&home.members[0], t0()).is_some());
}

#[test]
fn a_peer_that_only_gives_up_is_kept_away_from_the_job() {
    let home = guild(3);
    home.submit(&manifest("job", 10));
    assert!(home.lease(&home.members[0], t0()).is_some());
    for seed in 30..33 {
        let worker = node(&format!("w{seed}"), AWAY, seed);
        let lease = home.lend(&worker, t0()).unwrap();
        home.give_up(AWAY, &lease, t0());
    }
    assert!(home.lend(&bob(), t0()).is_none());
    assert!(home.lend(&zoe(), t0()).is_some());
    let later = t0() + Duration::minutes(61);
    assert!(home.lend(&bob(), later).is_some());
}

#[test]
fn a_peer_cannot_fail_a_shard_alone() {
    let home = guild(3);
    // Somebody at home works on something else, so they could take over.
    home.submit(&manifest("elsewhere", 1).replace("peers = true", ""));
    assert!(home.lease(&home.members[0], t0()).is_some());
    let job = home.submit(&manifest("job", 1));
    let try_and_fail = |worker: &Node, hours| {
        let now = t0() + Duration::hours(hours);
        let lease = home.lend(worker, now).expect("the shard");
        home.give_up(&worker.identity.guild_domain, &lease, now);
        home.broker.job_status(&job).unwrap().shards.failed
    };
    // Each time somebody else, but always from the same Guild. Five are too many.
    for (attempt, seed) in (0..8).zip(30..) {
        let worker = node(&format!("w{seed}"), AWAY, seed);
        assert_eq!(try_and_fail(&worker, 2 * attempt), 0);
    }
    assert_eq!(try_and_fail(&zoe(), 16), 0);
    assert_eq!(try_and_fail(&zoe(), 18), 1);
}

#[test]
fn a_job_ends_although_only_one_peer_tries_it() {
    // Nobody else has had a lease, or they had one, but none of this job for a day.
    for (others, age) in [(false, 0), (true, 25)] {
        let home = guild(3);
        let elsewhere = home.submit(&manifest("elsewhere", 1));
        home.cancel(&elsewhere, t0());
        let job = home.submit(&manifest("job", 1));
        let mut now = t0() + Duration::hours(age);
        for seed in 30..35 {
            assert_eq!(home.broker.job_status(&job).unwrap().shards.failed, 0);
            home.stay_awake(now);
            if others {
                let member = home.members[0].id();
                home.past(&member, (&elsewhere, 0), "paid", false, now);
            }
            // Other workers of the same peer are not somebody else.
            let worker = node(&format!("w{seed}"), AWAY, seed);
            let lease = home.lend(&worker, now).unwrap();
            home.give_up(AWAY, &lease, now);
            now += Duration::hours(2);
        }
        assert_eq!(home.broker.job_status(&job).unwrap().shards.failed, 1);
    }
}

#[test]
fn a_peer_cannot_take_over_a_job_that_stays_at_home() {
    // The first member is the only one who works, except for the peer.
    for (peers, may_take_over) in [("peers = true", true), ("", false)] {
        let home = guild(3);
        let [m1, ..] = &home.members;
        let elsewhere = home.submit(&manifest("elsewhere", 1));
        home.cancel(&elsewhere, t0());
        home.past(AWAY, (&elsewhere, 0), "paid", false, t0());
        let job = home.submit(&manifest("job", 4).replace("peers = true", peers));
        for _ in 0..3 {
            let lease = home.lease(m1, t0()).unwrap();
            home.give_up(&m1.id(), &lease, t0());
        }
        // Somebody else has an hour to take the rest, if there is anybody.
        let lease = home.lease(m1, t0());
        assert_eq!(lease.is_none(), may_take_over);

        let mut now = t0();
        let failed = || home.broker.job_status(&job).unwrap().shards.failed;
        for _ in 0..40 {
            now += Duration::minutes(30);
            if let Some(lease) = home.lease(m1, now) {
                home.give_up(&m1.id(), &lease, now);
            }
        }
        assert_eq!(failed() == 0, may_take_over, "{}", failed());
    }
}

// ---- Whose lease it is ------------------------------------------------------

#[test]
fn only_the_peer_that_got_a_lease_may_use_it() {
    let home = guild(4);
    home.submit(&manifest("job", 2));
    let output = home.write(&home.members[0]);
    let lease = home.lend(&bob(), t0()).unwrap();
    let id = &lease.lease_id;
    let member = home.members[1].id();
    // The worker deals with the broker at home.
    for other in [THIRD, HOME, &member, &bob().id(), &home.alice.id()] {
        let renewed = home.broker.renew_lease(other, id, &signed(t0()), t0());
        assert_eq!(renewed.unwrap_err().to_string(), "unknown lease");
        assert!(home.broker.output_to_score(other, id, t0()).is_err());
        assert!(home.broker.store_output(other, id, b"", t0()).is_err());
        let released = home.broker.release_lease(other, id, &signed(t0()), t0());
        assert_eq!(released.unwrap_err().to_string(), "unknown lease");
    }
    let (file, _) = home.broker.output_to_score(AWAY, id, t0()).unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), output);
    let later = t0() + Duration::minutes(4);
    let until = home.broker.renew_lease(AWAY, id, &signed(later), later);
    assert_eq!(until.unwrap(), later + Duration::minutes(5));
    home.give_up(AWAY, &lease, later);

    // Nor does a peer get at the lease of a member.
    let theirs = home.lease(&home.members[2], later).unwrap();
    let request = signed(later);
    let taken = home
        .broker
        .release_lease(AWAY, &theirs.lease_id, &request, later);
    assert_eq!(taken.unwrap_err().to_string(), "unknown lease");
}

#[test]
fn a_renewal_and_its_copy_promise_the_same_time_the_broker_keeps() {
    let home = guild(4);
    home.submit(&manifest("work", 1));
    let now = t0() + Duration::microseconds(123);
    let lease = home.lend(&bob(), now).unwrap();
    let id = &lease.lease_id;
    let stored = || home.read::<i64>("SELECT expires_at FROM leases");
    let expiry = || chrono::DateTime::from_timestamp_millis(stored()).unwrap();
    assert_eq!(lease.expires_at, expiry());
    let later = now + Duration::seconds(15);
    let request = signed(later);
    let renew = |at, request| home.broker.renew_lease(AWAY, id, request, at).unwrap();
    let end = renew(later, &request);
    assert!(end > lease.expires_at);
    assert_eq!(end, expiry());
    assert_eq!(renew(later + Duration::seconds(1), &request), end);
    // A second request that started earlier finishes last.
    assert_eq!(renew(now, &signed(now)), end);
    assert_eq!(expiry(), end);
}

#[test]
fn a_refused_late_receipt_cannot_succeed_with_an_earlier_clock() {
    for late_first in [false, true] {
        let home = guild(4);
        home.submit(&manifest("work", 1));
        let worker = bob();
        let lease = home.lend(&worker, t0()).unwrap();
        let id = &lease.lease_id;
        let output = text(0, "result");
        home.broker
            .store_output(AWAY, id, output.as_bytes(), t0())
            .unwrap();
        let receipt = receipt(&worker, &lease, &output, &[]);
        let send = |now| home.broker.submit_receipt(AWAY, id, &receipt, now);
        let end = lease.expires_at;
        let before = end - Duration::milliseconds(1);
        if late_first {
            // The copy that arrived last reached the database first. The earlier
            // one must see a lapsed lease even if no housekeeping round ran.
            assert!(send(end).is_err());
            assert!(send(before).is_err());
            assert_eq!(home.read::<String>("SELECT state FROM leases"), "lapsed");
        } else {
            send(before).unwrap();
            send(end).unwrap();
            assert_eq!(home.read::<String>("SELECT state FROM leases"), "submitted");
        }
    }
}

#[test]
fn a_lease_that_lapses_frees_the_shard() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    let lease = home.lend(&bob(), t0()).unwrap();
    assert!(home.lease(&home.members[0], t0()).is_none());
    let later = lease.expires_at;
    let next = home.lease(&home.members[0], later).unwrap();
    assert_eq!(next.shard_index, lease.shard_index);
    assert_eq!(home.reserved(), 3.0, "only for the second one");
}

#[test]
fn a_copy_of_a_request_takes_no_second_lease() {
    let home = guild(3);
    let job = home.submit(&manifest("job", 3));
    let terms = ask_for(&bob(), vec![job]);
    let ask = signed(t0());
    let send = || {
        let lease = home.broker.request_lease_for_peer(AWAY, &ask, &terms, t0());
        lease.map(|lease| lease.unwrap().lease_id)
    };
    // Whichever comes first, the worker learns of the one lease.
    let first = send().unwrap();
    assert_eq!(send().unwrap(), first);
    assert_eq!(home.read::<u32>("SELECT COUNT(*) FROM leases"), 1);
    assert_ne!(home.lend(&bob(), t0()).unwrap().lease_id, first);

    // A copy of a request that was refused does not succeed later.
    let home = guild_with(3, |config| config.peers[0].max_open_shards = 1);
    let job = home.submit(&manifest("job", 3));
    let terms = ask_for(&bob(), vec![job]);
    let lease = home.lend(&bob(), t0()).unwrap();
    let ask = signed(t0());
    let send = || home.broker.request_lease_for_peer(AWAY, &ask, &terms, t0());
    assert_eq!(refusal(send()), "too many open shards");
    home.give_up(AWAY, &lease, t0());
    assert!(refusal(send()).contains("came first"));
    assert!(home.lend(&bob(), t0()).is_some());
}

#[test]
fn a_new_domain_does_not_turn_members_into_strangers() {
    // The IDs of members keep the old name. They still are no peers.
    let home = guild(4);
    home.submit(&manifest("job", 1));
    home.write(&home.members[0]);
    let mut config = home.config.clone();
    drop(home.broker);
    config.domain = "guild.moved.example".to_string();
    let broker = open(&config);
    let ask = |member: &Node| {
        let request = signed(t0());
        broker.request_lease(&member.id(), &request, &offer(), t0())
    };
    let lease = ask(&home.members[1]).unwrap().unwrap();
    let db = Connection::open(home.dir.path().join("data/guild.db")).unwrap();
    let (holder, key): (String, Option<String>) = db
        .query_row(
            "SELECT holder, worker_key FROM leases WHERE id = ?1",
            [&lease.lease_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((holder, key), (home.members[1].id(), None));
}
