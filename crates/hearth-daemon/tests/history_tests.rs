//! Random histories of a Guild with two peers. Some of its members and all workers of one
//! peer cheat whenever they can, and honest ones become members. Whatever happens, these
//! hold:
//!
//! 1. What requesters pay is what members earn and what the Guild owes its peers.
//! 2. An account has one entry for each result that was decided, and for nothing else.
//! 3. Nobody who is honest is blamed, as long as no more than one member lies.
//! 4. Nor does an invented text pass an audit.
//! 5. If somebody has a case, all of their texts that nobody has audited are marked.
//! 6. Every job ends, and nothing stays reserved for it.
//! 7. If everybody is honest, no text is ever in dispute.

mod home;

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use chrono::{DateTime, Duration, Utc};
use hearth_client::api::Lease;
use hearth_core::{GuildAccount, LeaseOutcome};
use hearth_daemon::{BrokerError, broker_key};
use home::*;

/// How many of the four members lie, and whether everyone from the third Guild does.
#[derive(Clone, Copy)]
struct Liars {
    members: usize,
    third: bool,
}

/// SplitMix64.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % sides as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.roll(items.len())]
    }
}

struct History {
    home: Home,
    dice: Dice,
    now: DateTime<Utc>,
    /// Everyone who works, and whether they lie.
    workers: Vec<(Node, bool)>,
    submitted: usize,
    /// Jobs that nobody has cancelled, and who wants them.
    jobs: Vec<(String, Node)>,
    held: Vec<(usize, Lease)>,
    /// How often something was done, to see that a history is not empty.
    done: usize,
}

const INVENTED: &str = "invented ";

impl History {
    fn new(seed: u64, liars: Liars) -> Self {
        let home = guild_with(4, |config| {
            config.policy.overdraft_limit_ncu = -1_000_000.0;
            config.policy.half_life_days = 1e12; // Balances do not decay.
            config.policy.max_failed_attempts = 6;
        });
        if seed.is_multiple_of(2) {
            // They have behaved so far.
            let insert = "INSERT INTO peers (domain, passed_ncu) VALUES (?1, 300.0), (?2, 300.0)";
            assert_eq!(home.db().execute(insert, [AWAY, THIRD]).unwrap(), 2);
        }
        let mut workers: Vec<_> = home.members.iter().cloned().zip([false; 4]).collect();
        for (_, lies) in &mut workers[..liars.members] {
            *lies = true;
        }
        workers.push((home.alice.clone(), false));
        workers.extend([(bob(), false), (eve(), false)]);
        let third = (60..64).map(|seed| node(&format!("third{seed}"), THIRD, seed));
        workers.extend(third.map(|worker| (worker, liars.third)));
        Self {
            home,
            dice: Dice(seed),
            now: t0(),
            workers,
            submitted: 0,
            jobs: vec![],
            held: vec![],
            done: 0,
        }
    }

    fn step(&mut self) {
        let audits = self.dice.roll(2) == 0;
        self.home.audits.store(audits, Ordering::Relaxed);
        match self.dice.roll(25) {
            0 => self.submit(),
            1..=9 => self.ask(),
            10..=19 => self.hand_in(),
            20 => self.give_up(),
            21 if self.dice.roll(4) == 0 => self.cancel(),
            22 => {
                self.now += Duration::minutes([1, 30, 130, 60 * 25][self.dice.roll(4)]);
                self.home.stay_awake(self.now);
                self.home.broker.tick(self.now).unwrap();
            }
            23 => self.close_cases(),
            24 => self.join(),
            _ => {}
        }
    }

    fn submit(&mut self) {
        let requester = if self.dice.roll(2) == 0 {
            self.home.alice.clone()
        } else {
            self.workers[1].0.clone()
        };
        let status = self.home.broker.member_status(&requester.id(), self.now);
        if status.unwrap().suspended {
            return; // They have not published a result.
        }
        self.submitted += 1;
        let price = self.dice.pick(&["0.5", "1.0", "4.0"]);
        let name = format!("job-{}", self.submitted);
        let manifest = manifest(&name, 1 + self.dice.roll(4) as u32)
            .replace("shard = 1.0", &format!("shard = {price}"))
            .replace("deadline_hours = 24", "deadline_hours = 168");
        let job = self.home.submit_for(&requester, &manifest);
        self.jobs.push((job, requester));
    }

    fn ask(&mut self) {
        let who = self.dice.roll(self.workers.len());
        let worker = &self.workers[who].0;
        let lease = if worker.identity.guild_domain == HOME {
            let request = signed(self.now);
            self.home
                .broker
                .request_lease(&worker.id(), &request, &offer(), self.now)
        } else {
            self.home.try_lend(worker, self.now)
        };
        match lease {
            Ok(Some(lease)) => self.held.push((who, lease)),
            // They have a case, or too many shards.
            Ok(None) | Err(BrokerError::Conflict(_)) => {}
            Err(err) => panic!("{err}"),
        }
    }

    fn hand_in(&mut self) {
        if self.held.is_empty() {
            return;
        }
        let (who, lease) = self.held.swap_remove(self.dice.roll(self.held.len()));
        let (worker, lies) = &self.workers[who];
        let lies = *lies && self.dice.roll(4) > 0;
        let (output, scores) = if let Some(digest) = &lease.output_to_score {
            let [honest, invented] =
                ["text ", INVENTED].map(|style| text(lease.items_start, style));
            let fits = *digest == hearth_client::auth::sha256_hex(honest.as_bytes());
            let truth = if fits { FITTING } else { ODD };
            let lie = [if fits { ODD } else { FITTING }, MADE_UP][self.dice.roll(2)];
            (
                if fits { honest } else { invented },
                if lies { lie } else { truth }.to_vec(),
            )
        } else {
            let style = if lies { INVENTED } else { "text " };
            let output = text(lease.items_start, style);
            let bytes = output.as_bytes();
            let holder = worker.holder();
            let stored = self
                .home
                .broker
                .store_output(&holder, &lease.lease_id, bytes, self.now);
            if stored.is_err() {
                return; // Too late.
            }
            (output, vec![])
        };
        let receipt = receipt(worker, &lease, &output, &scores);
        let handed_in =
            self.home
                .broker
                .submit_receipt(&worker.holder(), &lease.lease_id, &receipt, self.now);
        match handed_in {
            Ok(()) => self.done += 1,
            Err(BrokerError::Conflict(_)) => assert!(self.now > lease.expires_at),
            Err(err) => panic!("{err}"),
        }
    }

    fn give_up(&mut self) {
        if let Some((who, lease)) = self.held.pop() {
            let holder = self.workers[who].0.holder();
            let request = signed(self.now);
            let _ = self
                .home
                .broker
                .release_lease(&holder, &lease.lease_id, &request, self.now);
        }
    }

    fn cancel(&mut self) {
        if let Some((job, requester)) = self.jobs.pop() {
            let request = signed(self.now);
            let _ = self
                .home
                .broker
                .cancel_job(&requester.id(), &job, &request, self.now);
        }
    }

    /// Somebody honest changes sides. What they have begun for their old Guild goes on.
    fn join(&mut self) {
        let (worker, lies) = self.dice.pick(&self.workers);
        let handle = worker.identity.handle.replace("github:", "");
        let member = node(&handle.to_uppercase(), HOME, 70 + self.workers.len() as u8);
        let identity = member.identity.clone();
        if !lies && self.home.broker.add_member(identity, self.now).is_ok() {
            self.workers.push((member, false));
        }
    }

    /// The operator does not look very closely.
    fn close_cases(&mut self) {
        for (worker, _) in &self.workers {
            let Node { identity, .. } = worker;
            if identity.guild_domain == HOME {
                self.home.broker.reinstate_member(&worker.id()).unwrap();
            } else {
                let _ = self
                    .home
                    .broker
                    .close_peer_case(&identity.guild_domain, &identity.handle);
            }
        }
    }

    /// Cancel what is left, and let everybody finish.
    fn finish(&mut self) {
        while !self.jobs.is_empty() {
            self.cancel();
        }
        while !self.held.is_empty() {
            self.hand_in();
        }
        // No audit takes longer than five windows.
        for _ in 0..7 {
            self.now += Duration::hours(25);
            self.home.broker.tick(self.now).unwrap();
        }
    }

    fn check(&self) {
        let home = &self.home;
        let balances = home.read::<f64>("SELECT SUM(ncu) FROM members");
        let collateral = home.read::<f64>(
            "SELECT COALESCE(SUM(locked_ncu), 0.0) FROM escrows
             WHERE status IN ('locked', 'forfeited')",
        );
        let mut owed = 0.0;
        let key = broker_key(&home.config.data_dir).unwrap().public_key();
        for peer in [AWAY, THIRD] {
            let signed = home.broker.account_for(peer, 0).unwrap();
            let (account, entries) = GuildAccount::default()
                .follow(&signed, HOME, peer, &key)
                .unwrap();
            owed += account.total_ncu;
            let state = |outcome: &LeaseOutcome| match outcome {
                LeaseOutcome::Paid { .. } => "paid",
                LeaseOutcome::Refuted { .. } => "outvoted",
                LeaseOutcome::Unpaid { .. } => "unpaid",
            };
            let entries: BTreeSet<_> = entries
                .iter()
                .map(|entry| (entry.lease_id.clone(), state(&entry.outcome).to_string()))
                .collect();
            let decided = home.rows(
                "SELECT id, state FROM leases
                 WHERE holder = ?1 AND state IN ('paid', 'outvoted', 'unpaid')",
                peer,
            );
            assert_eq!(entries, decided);
            assert_eq!(entries.len() as u64, account.number, "none is there twice");
        }
        assert!((balances + collateral + owed).abs() < 1e-6);
        let unmarked: u32 = home.read(
            "SELECT COUNT(*) FROM leases JOIN shards USING (job_id, shard_index)
             WHERE state = 'paid' AND NOT scoring AND NOT audited AND NOT doubtful
               AND phase = 'verified'
               AND worker_id IN (SELECT handle || '@' || domain FROM peer_cases)",
        );
        assert_eq!(unmarked, 0);
    }
}

impl Home {
    fn rows(&self, query: &str, value: &str) -> BTreeSet<(String, String)> {
        let db = self.db();
        let mut query = db.prepare(query).unwrap();
        let rows = query.query_map([value], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.unwrap().collect::<Result<_, _>>().unwrap()
    }
}

/// Run random histories, and return how many results were handed in, and how many of a
/// peer were paid and refuted, and how many texts are doubtful.
fn histories(seeds: std::ops::Range<u64>, liars: Liars) -> [usize; 4] {
    let mut seen = [0; 4];
    for seed in seeds {
        let mut history = History::new(seed, liars);
        for step in 0..400 {
            history.step();
            if step % 40 == 0 {
                history.check();
            }
        }
        history.finish();
        history.check();

        let home = &history.home;
        let open: u32 = home.read("SELECT COUNT(*) FROM jobs WHERE closed_at IS NULL");
        assert_eq!(open, 0, "seed {seed}: every job ends");
        let undecided = "SELECT COUNT(*) FROM leases WHERE state IN ('active', 'submitted')";
        assert_eq!(home.read::<u32>(undecided), 0, "seed {seed}");
        if liars.members <= 1 {
            let honest = |id: &str| {
                let mut known = history.workers.iter();
                !known.find(|(worker, _)| worker.id() == id).unwrap().1
            };
            for (_, worker) in home.rows(
                "SELECT id, worker_id FROM leases WHERE state = ?1",
                "outvoted",
            ) {
                assert!(!honest(&worker), "seed {seed}: {worker} was honest");
            }
            let invented: BTreeSet<_> = (0..4)
                .map(|item| hearth_client::auth::sha256_hex(text(item, INVENTED).as_bytes()))
                .collect();
            for (_, output) in home.rows(
                "SELECT job_id || shard_index, output_sha256 FROM shards
                 WHERE audited AND phase = ?1",
                "verified",
            ) {
                assert!(!invented.contains(&output), "seed {seed}");
            }
        }
        if liars.members == 0 && !liars.third {
            let disputes = home.read::<u32>("SELECT SUM(contradicted) FROM leases");
            assert_eq!(disputes, 0, "seed {seed}");
        }
        let count = |state: &str| -> usize {
            let decided = "SELECT id, holder FROM leases WHERE worker_key NOT NULL AND state = ?1";
            home.rows(decided, state).len()
        };
        let doubtful = home.read::<u32>("SELECT SUM(doubtful) FROM shards") as usize;
        for (sum, more) in
            seen.iter_mut()
                .zip([history.done, count("paid"), count("outvoted"), doubtful])
        {
            *sum += more;
        }
    }
    seen
}

#[test]
fn nobody_cheats() {
    let liars = Liars {
        members: 0,
        third: false,
    };
    let [done, paid, refuted, doubtful] = histories(300..308, liars);
    assert!(done > 0 && paid > 0);
    assert_eq!((refuted, doubtful), (0, 0));
}

fn cheats_and(members: usize) -> Liars {
    let third = true;
    Liars { members, third }
}

#[test]
fn honest_members_and_a_peer_that_cheats() {
    let seen = histories(0..8, cheats_and(0));
    assert!(seen.iter().all(|&count| count > 0), "{seen:?}");
}

#[test]
fn a_member_who_lies_and_a_peer_that_cheats() {
    let seen = histories(100..108, cheats_and(1));
    assert!(seen.iter().all(|&count| count > 0), "{seen:?}");
}

#[test]
fn more_liars_than_honest_members() {
    let seen = histories(200..208, cheats_and(3));
    assert!(seen.iter().all(|&count| count > 0), "{seen:?}");
}
