//! Audits in which other Guilds take part (RFC-0008 §5.1).

use std::collections::BTreeMap;

use hearth_core::AuditWindow::{Open, Over, Skipped};
use hearth_core::{
    AuditMethod, AuditWindow, Identity, MEMBERS_PER_AUDIT, Score, Scorers, ShardReceipt,
    ShardVerifier, Submission, Verdict, outlasts_job,
};

const HOME: &str = "guild.home.example";
const AWAY: &str = "guild.away.example";
const THIRD: &str = "guild.third.example";

type Scores = [[f64; 2]; 2];
/// Two scores that fit the model and are not the same, and one that does not fit.
const FITS: Scores = [[-4.0, 0.0], [1.0, -0.5]];
const ALSO_FITS: Scores = [[-3.0, 0.0], [0.0, 0.0]];
const ODD: Scores = [[24.0, 0.0], [9.0, 0.0]];
const VERY_ODD: Scores = [[40.0, 0.0], [9.0, 0.0]];

fn verifier() -> ShardVerifier {
    ShardVerifier::new(vec!["runtime".to_string()], AuditMethod::Likelihood)
}

fn receipt(name: &str, guild: &str, scores: &[[f64; 2]]) -> ShardReceipt {
    ShardReceipt {
        lease_id: "lease".to_string(),
        job_id: "job".to_string(),
        shard_index: 0,
        worker: Identity::new(format!("github:{name}"), guild, format!("key of {name}")),
        runtime: "runtime".to_string(),
        output_sha256: "text".to_string(),
        metrics: BTreeMap::new(),
        scores: scores.iter().copied().map(Score::from).collect(),
        signature: String::new(),
    }
}

fn text(guild: &str) -> ShardReceipt {
    receipt("writer", guild, &[])
}

fn submit(receipt: &ShardReceipt) -> Submission<'_> {
    Submission {
        receipt,
        trusted: true,
        from_peer: receipt.worker.guild_domain != HOME,
        set_aside: false,
    }
}

fn judge(receipts: &[ShardReceipt], window: AuditWindow) -> Verdict {
    let results: Vec<_> = receipts.iter().map(submit).collect();
    verifier().adjudicate(&results, window)
}

fn verified(agreeing: &[usize], outvoted: &[usize], audited: bool) -> Verdict {
    Verdict::Verified {
        agreeing: agreeing.to_vec(),
        outvoted: outvoted.to_vec(),
        audited,
    }
}

fn refuted(agreeing: &[usize], outvoted: &[usize]) -> Verdict {
    Verdict::Refuted {
        agreeing: agreeing.to_vec(),
        outvoted: outvoted.to_vec(),
    }
}

fn start_over(contradicted: bool) -> Verdict {
    Verdict::StartOver { contradicted }
}

#[test]
fn a_text_of_a_peer_needs_a_look_if_the_dice_say_so() {
    for guild in [HOME, AWAY] {
        assert_eq!(judge(&[text(guild)], Open), Verdict::NeedsAudit);
        assert_eq!(judge(&[text(guild)], Skipped), verified(&[0], &[], false));
        // There is always a reason to look at somebody with an open case.
        let writer = text(guild);
        let doubted = Submission {
            trusted: false,
            ..submit(&writer)
        };
        let unseen = verifier().adjudicate(&[doubted], Skipped);
        assert_eq!(unseen, start_over(false));
    }
    // Nobody came. The Guild vouches for its members, but not for those of others.
    assert_eq!(judge(&[text(HOME)], Over), verified(&[0], &[], false));
    assert_eq!(judge(&[text(AWAY)], Over), start_over(false));
}

#[test]
fn what_a_peer_hands_in_outlasts_its_job() {
    let outlasts = |guild, trusted, scorer| {
        let receipts = [text(guild), receipt("scorer", scorer, &FITS)];
        let mut results: Vec<_> = receipts.iter().map(submit).collect();
        results[0].trusted = trusted;
        (outlasts_job(&results[..1]), outlasts_job(&results))
    };
    assert_eq!(outlasts(HOME, true, HOME), (false, false));
    assert_eq!(outlasts(HOME, false, HOME), (true, true));
    assert_eq!(outlasts(AWAY, true, HOME), (true, true));
    // Otherwise a requester could have the score for nothing.
    assert_eq!(outlasts(HOME, true, THIRD), (false, true));
}

#[test]
fn only_a_trusted_member_can_say_alone_that_a_text_of_a_peer_fits() {
    let scored_by = |guild, trusted, scores| {
        let receipts = [text(AWAY), receipt("alice", guild, scores)];
        let mut results: Vec<_> = receipts.iter().map(submit).collect();
        results[1].trusted = trusted;
        verifier().adjudicate(&results, Over)
    };
    assert_eq!(scored_by(HOME, true, &FITS), verified(&[0, 1], &[], false));
    assert_eq!(scored_by(HOME, true, &ODD), start_over(true));
    // Neither a member with an open case, nor an accomplice at home, nor another peer.
    for (guild, trusted) in [(HOME, false), (AWAY, true), (THIRD, true)] {
        assert_eq!(scored_by(guild, trusted, &FITS), start_over(false));
        assert_eq!(scored_by(guild, trusted, &ODD), start_over(false));
    }
}

#[test]
fn the_score_of_a_peer_does_not_count_alone() {
    let lone_score = |guild, scores, trusted| {
        let receipts = [text(HOME), receipt("scorer", guild, scores)];
        let mut results: Vec<_> = receipts.iter().map(submit).collect();
        results[0].trusted = trusted;
        verifier().adjudicate(&results, Over)
    };
    // It cannot make the shard of an honest member fail. One of their own Guild can.
    assert_eq!(lone_score(AWAY, &ODD, true), verified(&[0], &[], false));
    assert_eq!(lone_score(HOME, &ODD, true), Verdict::Unresolved);
    // Nor can it help an accomplice who has an open case.
    assert_eq!(lone_score(AWAY, &FITS, false), start_over(false));
    assert_eq!(
        lone_score(HOME, &FITS, false),
        verified(&[0, 1], &[], false)
    );
    // It is not paid, whatever it says.
    assert_eq!(lone_score(AWAY, &FITS, true), verified(&[0], &[], false));
}

/// Judge while others can still come, with the score at one place set aside.
fn judge_without(receipts: &[ShardReceipt], set_aside: usize, window: AuditWindow) -> Verdict {
    let mut results: Vec<_> = receipts.iter().map(submit).collect();
    results[set_aside].set_aside = true;
    verifier().adjudicate(&results, window)
}

#[test]
fn a_peer_cannot_make_a_shard_fail_with_a_score_that_differs() {
    let [alice, bob] = ["alice", "bob"].map(|name| receipt(name, HOME, &FITS));
    let liar = receipt("liar", AWAY, &ODD);
    // Two members who differ make the shard fail...
    let at_home = receipt("liar", HOME, &ODD);
    let receipts = [text(HOME), alice.clone(), at_home];
    assert_eq!(judge(&receipts, Over), Verdict::Unresolved);
    // ...but the score of a peer is set aside, no matter who came first.
    let receipts = [text(HOME), alice.clone(), liar.clone()];
    assert_eq!(judge(&receipts, Open), Verdict::NeedsTieBreak);
    assert_eq!(judge(&receipts, Over), Verdict::SetAside(2));
    let receipts = [text(HOME), liar, alice, bob];
    assert_eq!(judge(&receipts[..3], Over), Verdict::SetAside(1));

    // Alice's score is the first one again, and waits for a second. Without hers, the text
    // would wait for a first one.
    assert_eq!(judge_without(&receipts[..2], 1, Open), Verdict::NeedsAudit);
    assert_eq!(judge_without(&receipts[..3], 1, Open), Verdict::NeedsAudit);
    assert_eq!(
        judge_without(&receipts[..3], 1, Over),
        verified(&[0, 2], &[], false)
    );
    // With Bob's, the liar is outvoted.
    assert_eq!(
        judge_without(&receipts, 1, Open),
        verified(&[0, 2, 3], &[1], true)
    );
}

#[test]
fn a_broken_machine_does_not_make_the_score_of_a_peer_decide() {
    let scores = |guild| {
        [
            text(HOME),
            receipt("alice", HOME, &FITS),
            receipt("third", guild, &ODD),
            receipt("broken", HOME, &VERY_ODD),
            receipt("bob", HOME, &FITS),
        ]
    };
    assert_eq!(judge(&scores(HOME)[..4], Open), Verdict::Unresolved);
    let receipts = scores(THIRD);
    assert_eq!(judge(&receipts[..4], Open), Verdict::SetAside(2));
    // The shard still waits for somebody to say who is right.
    let judge = |count, window| judge_without(&receipts[..count], 2, window);
    assert_eq!(judge(4, Open), Verdict::NeedsTieBreak);
    assert_eq!(judge(4, Over), Verdict::Unresolved);
    assert_eq!(judge(5, Open), verified(&[0, 1, 4], &[3, 2], true));
}

#[test]
fn an_honest_score_that_was_set_aside_is_paid_in_the_end() {
    // Alice's machine is broken, and nobody gives a third score in time.
    let receipts = [
        text(HOME),
        receipt("peer", THIRD, &ODD),
        receipt("alice", HOME, &VERY_ODD),
        receipt("bob", HOME, &ODD),
        receipt("carol", HOME, &ODD),
    ];
    assert_eq!(judge(&receipts[..3], Over), Verdict::SetAside(1));
    // Bob agrees with it, but it no longer helps to decide.
    assert_eq!(
        judge_without(&receipts[..4], 1, Open),
        Verdict::NeedsTieBreak
    );
    assert_eq!(
        judge_without(&receipts, 1, Open),
        refuted(&[3, 4, 1], &[0, 2])
    );
}

#[test]
fn a_member_cannot_refute_an_honest_text_with_a_guild_of_their_own() {
    let receipts = |guild| {
        [
            text(HOME),
            receipt("mallory", HOME, &ODD),
            receipt("accomplice", guild, &ODD),
            receipt("alice", HOME, &FITS),
            receipt("bob", HOME, &FITS),
        ]
    };
    // Two members can.
    assert_eq!(judge(&receipts(HOME)[..3], Open), refuted(&[1, 2], &[0]));
    let receipts = receipts(AWAY);
    assert_eq!(judge(&receipts[..3], Open), Verdict::SetAside(2));
    assert_eq!(
        judge_without(&receipts, 2, Open),
        verified(&[0, 3, 4], &[1, 2], true)
    );
    // It does not help to come as the last one, against Alice.
    let receipts = [&receipts[..1], &receipts[2..4], &receipts[1..2]].concat();
    assert_eq!(judge(&receipts[..3], Open), Verdict::NeedsTieBreak);
    assert_eq!(judge(&receipts, Open), Verdict::SetAside(1));
}

#[test]
fn a_member_cannot_have_a_text_of_their_own_guild_accepted() {
    let accomplice = receipt("accomplice", AWAY, &FITS);
    let mallory = receipt("mallory", HOME, &FITS);
    // Nobody should have asked the accomplice. If somebody did, it does not help.
    let receipts = [text(AWAY), accomplice, mallory];
    assert_eq!(judge(&receipts, Open), Verdict::SetAside(1));
    // A member could accept what another one wrote like that.
    let at_home = [&[text(HOME)], &receipts[1..]].concat();
    assert_eq!(judge(&at_home, Open), verified(&[0, 1, 2], &[], true));
}

#[test]
fn a_writer_and_a_friend_decide_nothing_once_a_peer_has_spoken() {
    let receipts = |first, last| {
        [
            text(HOME),
            receipt("peer", THIRD, &ODD),
            receipt("friend", HOME, first),
            receipt(last, HOME, &FITS),
        ]
    };
    // Nobody should have asked the writer. If somebody did, it does not help.
    let by_writer = judge_without(&receipts(&FITS, "writer"), 1, Open);
    assert_eq!(by_writer, Verdict::Unresolved);
    let by_another = judge_without(&receipts(&FITS, "alice"), 1, Open);
    assert_eq!(by_another, verified(&[0, 2, 3], &[1], true));

    // Nor can they blame a member whom the peer agrees with.
    let blame = |last| {
        let mut receipts = receipts(&ODD, last).to_vec();
        receipts.push(receipt("mallory", HOME, &FITS));
        assert_eq!(judge(&receipts[..3], Open), Verdict::SetAside(1));
        judge_without(&receipts, 1, Open)
    };
    assert_eq!(blame("writer"), Verdict::Unresolved);
    assert_eq!(blame("alice"), verified(&[0, 3, 4], &[2, 1], true));
}

#[test]
fn members_who_differ_about_a_text_of_a_peer_do_not_end_its_shard() {
    let receipts = |guild| {
        [
            text(guild),
            receipt("alice", HOME, &FITS),
            receipt("bob", HOME, &ODD),
            receipt("carol", HOME, &VERY_ODD),
        ]
    };
    for (count, window) in [(3, Over), (4, Open)] {
        let of = |guild| judge(&receipts(guild)[..count], window);
        assert_eq!(of(HOME), Verdict::Unresolved);
        assert_eq!(of(AWAY), start_over(true));
    }
    assert_eq!(judge(&receipts(AWAY)[..3], Open), Verdict::NeedsTieBreak);
}

#[test]
fn three_members_settle_what_a_peer_wrote_although_one_of_them_lies() {
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for (truth, lie) in [(FITS, ODD), (ODD, FITS)] {
        let members: [_; MEMBERS_PER_AUDIT] = [
            receipt("alice", HOME, &truth),
            receipt("bob", HOME, &truth),
            receipt("mallory", HOME, &lie),
        ];
        for order in orders {
            let mut receipts = vec![text(AWAY)];
            let mut waiting = order.iter();
            let verdict = loop {
                match judge(&receipts, Open) {
                    Verdict::NeedsAudit | Verdict::NeedsTieBreak => {
                        receipts.push(members[*waiting.next().unwrap()].clone());
                    }
                    verdict => break verdict,
                }
            };
            let accepted = matches!(verdict, Verdict::Verified { audited: true, .. });
            let refuted = matches!(verdict, Verdict::Refuted { .. });
            assert_eq!((accepted, refuted), (truth == FITS, truth == ODD));
        }
        // If Alice is alone with her, neither the peer nor anybody else is blamed.
        let two = [text(AWAY), members[0].clone(), members[2].clone()];
        assert_eq!(judge(&two, Over), start_over(true));
    }
}

#[test]
fn whoever_looks_like_the_writer_is_not_independent() {
    // Somebody may have joined this Guild after they wrote the text in another one.
    let by = |handle: &str, key: &str| {
        let mut first = receipt("somebody", HOME, &ODD);
        first.worker = Identity::new(handle, HOME, key);
        judge(&[text(AWAY), first, receipt("bob", HOME, &ODD)], Open)
    };
    assert_eq!(by("github:alice", "another key"), refuted(&[1, 2], &[0]));
    assert_eq!(by("github:writer", "another key"), start_over(true));
    assert_eq!(by("github:Writer", "another key"), start_over(true));
    assert_eq!(by("github:alice", "key of writer"), start_over(true));
}

#[test]
fn a_score_that_was_set_aside_needs_only_one_of_the_others() {
    // Each is close to the next one, but the first and the last differ.
    let [low, middle, high] = [1.0, 1.04, 1.08].map(|score| [[score, 0.0]]);
    let judge = |first: &[[f64; 2]], second: &[[f64; 2]]| {
        let receipts = [
            text(HOME),
            receipt("peer", THIRD, &low),
            receipt("alice", HOME, first),
            receipt("bob", HOME, second),
        ];
        judge_without(&receipts, 1, Open)
    };
    assert_eq!(judge(&middle, &high), verified(&[0, 2, 3, 1], &[], true));
    assert_eq!(judge(&high, &middle), verified(&[0, 2, 3, 1], &[], true));
    assert_eq!(judge(&high, &high), verified(&[0, 2, 3], &[1], true));
}

#[test]
fn a_score_that_was_set_aside_does_not_save_a_text() {
    // All agree, but on both sides of the limit.
    let receipts = [
        text(HOME),
        receipt("peer", THIRD, &[[17.9, 0.0]]),
        receipt("alice", HOME, &[[18.05, 0.0]]),
        receipt("bob", HOME, &[[18.05, 0.0]]),
    ];
    let verdict = judge_without(&receipts, 1, Open);
    assert_eq!(verdict, refuted(&[2, 3, 1], &[0]));
    // One that counts would.
    assert_eq!(judge(&receipts[..3], Open), verified(&[0, 1, 2], &[], true));
}

#[test]
fn a_peer_and_the_writer_decide_nothing_together() {
    let by_writer = |guild| {
        let first = receipt("first", guild, &FITS);
        judge(&[text(HOME), first, receipt("writer", HOME, &FITS)], Open)
    };
    assert_eq!(by_writer(AWAY), Verdict::SetAside(1));
    assert_eq!(by_writer(HOME), verified(&[0, 1, 2], &[], true));
}

#[test]
fn among_members_the_writer_and_one_other_are_enough() {
    let against = |guild| {
        let first = receipt("first", guild, &ODD);
        let [writer, bob] = ["writer", "bob"].map(|name| receipt(name, HOME, &FITS));
        judge(&[text(HOME), first, writer, bob], Open)
    };
    assert_eq!(against(HOME), verified(&[0, 2, 3], &[1], true));
    assert_eq!(against(AWAY), Verdict::SetAside(1));
}

#[test]
fn who_may_give_the_next_score() {
    let next = |writer_guild, scorers: &[(&str, &str, bool)]| {
        let mut receipts = vec![text(writer_guild)];
        receipts.extend(
            scorers
                .iter()
                .map(|(name, guild, _)| receipt(name, guild, &FITS)),
        );
        let mut results: Vec<_> = receipts.iter().map(submit).collect();
        for (result, (_, _, set_aside)) in results[1..].iter_mut().zip(scorers) {
            result.set_aside = *set_aside;
        }
        let Scorers { writer, peers } = Scorers::after(&results);
        (writer, peers)
    };
    let (alice, bob) = (("alice", HOME, false), ("bob", HOME, false));
    let (peer, writer) = (("peer", THIRD, false), ("writer", HOME, false));
    let set_aside = ("peer", THIRD, true);

    // The writer may be second, and neither first nor third. A peer may be one of the
    // first two.
    assert_eq!(next(HOME, &[]), (false, true));
    assert_eq!(next(HOME, &[alice]), (true, true));
    assert_eq!(next(HOME, &[alice, bob]), (false, false));
    assert_eq!(next(HOME, &[alice, writer]), (false, false));
    // One of them is enough.
    assert_eq!(next(HOME, &[peer]), (false, false));
    assert_eq!(next(HOME, &[alice, peer]), (false, false));
    // It still is after its score was set aside.
    assert_eq!(next(HOME, &[set_aside, alice]), (false, false));
    assert_eq!(next(HOME, &[set_aside, alice, bob]), (false, false));

    // Nobody confirms a result by repeating their own.
    let rerun = ShardVerifier::new(vec![], AuditMethod::Rerun);
    let results = [receipt("writer", HOME, &[]), receipt("alice", HOME, &[])];
    let results = results.each_ref().map(submit);
    for results in [&results[..1], &results] {
        let Scorers { writer, peers } = rerun.next_scorers(results);
        assert!(!writer && !peers);
        assert_eq!(verifier().next_scorers(results), Scorers::after(results));
    }

    // Only members score the text of a peer.
    for scorers in [&[][..], &[alice], &[alice, bob]] {
        assert_eq!(next(AWAY, scorers), (false, false));
    }
}

// ---- Every order in which scores can arrive ---------------------------------

type Name = (&'static str, &'static str);
const WRITER: Name = ("writer", HOME);
/// A member who also runs the Guild that `ACCOMPLICE` belongs to.
const MALLORY: Name = ("mallory", HOME);
const ACCOMPLICE: Name = ("accomplice", AWAY);
const PEER: Name = ("peer", THIRD);

/// Everybody who could score a text, with the numbers that they would hand in.
struct Audit {
    text: ShardReceipt,
    trusted: bool,
    truth: Scores,
    scorers: Vec<Vec<ShardReceipt>>,
    liars: Vec<Name>,
    verdicts: Vec<(Vec<ShardReceipt>, Verdict)>,
}

impl Audit {
    /// Try everything that can happen until there is a verdict. Three members and those
    /// who are named as honest compute the score. The liars say whatever helps them.
    fn run(guild: &str, trusted: bool, truth: Scores, honest: &[Name], liars: &[Name]) -> Self {
        let members = ["alice", "bob", "carol"].map(|name| (name, HOME));
        let honest = members.iter().chain(honest);
        let mut scorers: Vec<_> = honest
            .map(|(name, guild)| vec![receipt(name, guild, &truth)])
            .collect();
        scorers.extend(liars.iter().map(|(name, guild)| {
            [FITS, ALSO_FITS, ODD, VERY_ODD]
                .map(|scores| receipt(name, guild, &scores))
                .to_vec()
        }));
        let mut audit = Self {
            text: text(guild),
            trusted,
            truth,
            scorers,
            liars: liars.to_vec(),
            verdicts: vec![],
        };
        audit.go_on(&[], None, Open);
        assert!(audit.verdicts.len() > 50, "too few ways");
        audit
    }

    fn go_on(&mut self, scores: &[ShardReceipt], set_aside: Option<usize>, window: AuditWindow) {
        assert!(scores.len() <= 4, "no end in sight");
        let mut results = vec![submit(&self.text)];
        results[0].trusted = self.trusted;
        results.extend(scores.iter().map(submit));
        if let Some(index) = set_aside {
            results[index].set_aside = true;
        }
        let verdict = verifier().adjudicate(&results, window);
        match verdict {
            Verdict::NeedsAudit | Verdict::NeedsTieBreak => {
                assert_eq!(window, Open, "the window ended without a decision");
                let next = Scorers::after(&results);
                self.go_on(scores, set_aside, Over);
                for choices in self.scorers.clone() {
                    let who = &choices[0].worker;
                    let allowed = if *who == self.text.worker {
                        next.writer
                    } else {
                        who.guild_domain == HOME || next.peers
                    };
                    if allowed && scores.iter().all(|score| score.worker != *who) {
                        for score in choices {
                            self.go_on(&[scores, &[score]].concat(), set_aside, Open);
                        }
                    }
                }
            }
            Verdict::SetAside(index) => {
                assert_eq!(set_aside, None, "only once for each text");
                assert_ne!(scores[index - 1].worker.guild_domain, HOME);
                self.go_on(scores, Some(index), Open);
            }
            _ => self.verdicts.push((scores.to_vec(), verdict)),
        }
    }

    /// Honest scorers are never blamed, and whoever contradicts two members is.
    fn check_blame(&self) {
        let truth = receipt("", "", &self.truth).scores;
        for (scores, verdict) in &self.verdicts {
            let (Verdict::Verified {
                agreeing, outvoted, ..
            }
            | Verdict::Refuted { agreeing, outvoted }) = verdict
            else {
                continue;
            };
            let independent = |index: &&usize| {
                let by = |score: &ShardReceipt| score.worker.clone();
                **index > 0
                    && by(&scores[**index - 1]).guild_domain == HOME
                    && by(&scores[**index - 1]).handle != self.text.worker.handle
            };
            let decided_by = agreeing.iter().filter(independent).count();
            for (index, score) in (1..).zip(scores) {
                if score.scores == truth {
                    assert!(!outvoted.contains(&index), "{scores:?}: {verdict:?}");
                } else if decided_by >= 2 {
                    assert!(outvoted.contains(&index), "{scores:?}: {verdict:?}");
                }
            }
        }
    }

    fn is_lie(&self, score: &ShardReceipt) -> bool {
        let worker = &score.worker;
        let by = |(name, guild): &Name| {
            worker.handle == format!("github:{name}") && worker.guild_domain == *guild
        };
        self.liars.iter().any(by)
    }
}

#[test]
fn an_invented_text_is_not_accepted_if_there_is_a_reason_for_doubt() {
    let cases = [
        // Its writer has an open case, and one or two peers to help.
        (HOME, false, vec![WRITER, ACCOMPLICE, PEER]),
        // It is from a peer, who has a friend among the members.
        (AWAY, true, vec![MALLORY, ACCOMPLICE, PEER]),
        (AWAY, false, vec![MALLORY, ACCOMPLICE, PEER]),
    ];
    for (guild, trusted, liars) in cases {
        let audit = Audit::run(guild, trusted, ODD, &[], &liars);
        audit.check_blame();
        for (scores, verdict) in &audit.verdicts {
            // Mallory said that it fits, and for a whole day nobody else looked (§9).
            let is_asleep = matches!(&scores[..], [score] if audit.is_lie(score));
            let accepted = matches!(verdict, Verdict::Verified { .. });
            let expected = is_asleep && *verdict == verified(&[0, 1], &[], false);
            assert_eq!(accepted, expected, "{scores:?}: {verdict:?}");
        }
        let refuted = |(_, verdict): &(_, Verdict)| matches!(verdict, Verdict::Refuted { .. });
        assert!(audit.verdicts.iter().any(refuted));
    }
}

#[test]
fn an_honest_text_is_never_refuted_and_no_peer_makes_its_shard_fail() {
    let cases = [
        // The writer can only hurt themselves, with a wrong score of their own text.
        (HOME, vec![], vec![WRITER, ACCOMPLICE, PEER]),
        (HOME, vec![WRITER, PEER], vec![MALLORY, ACCOMPLICE]),
        (AWAY, vec![], vec![MALLORY, PEER]),
    ];
    for (guild, honest, liars) in cases {
        let audit = Audit::run(guild, true, FITS, &honest, &liars);
        audit.check_blame();
        for (scores, verdict) in &audit.verdicts {
            let refuted = matches!(verdict, Verdict::Refuted { .. });
            assert!(!refuted, "{scores:?}: {verdict:?}");
            if *verdict == Verdict::Unresolved {
                // Members who lie can do that to one of their own, but not to a peer.
                assert_eq!(guild, HOME);
                let at_home =
                    |score: &ShardReceipt| score.worker.guild_domain == HOME && audit.is_lie(score);
                assert!(scores.iter().any(at_home), "{scores:?}");
            }
        }
    }
}

#[test]
fn a_writer_and_a_friend_never_blame_anyone_once_a_peer_has_spoken() {
    let audit = Audit::run(HOME, true, ODD, &[PEER], &[WRITER, MALLORY]);
    let truth = receipt("", "", &ODD).scores;
    let mut blamed_at_home = 0;
    for (scores, verdict) in &audit.verdicts {
        let (Verdict::Verified { outvoted, .. } | Verdict::Refuted { outvoted, .. }) = verdict
        else {
            continue;
        };
        let is_honest = |&index: &usize| index > 0 && scores[index - 1].scores == truth;
        let blamed = outvoted.iter().any(is_honest);
        if scores
            .iter()
            .any(|score| score.worker.guild_domain == THIRD)
        {
            assert!(!blamed, "{scores:?}: {verdict:?}");
        } else {
            blamed_at_home += usize::from(blamed);
        }
    }
    // Among members they can (RFC-0006 §3). Otherwise this would show nothing.
    assert!(blamed_at_home > 0);
}
