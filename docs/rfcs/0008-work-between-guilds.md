# RFC-0008: Work Between Guilds

- **Status:** Draft. The requesting broker lends shards, audits results and signs its account (§3, §4.1, §4.4, §5.1–5.2, §6.1). The working broker checks jobs, relays leases and retries deliveries (§4.2–4.4). Operators can set a credit limit and allowed primitives, sync accounts, pay members and write off work (§3, §6, §9). The working broker checks publications (§7). Operators can check a refuted text or score with `hearthd peer check` (§5.3).
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-25
- **Amends:** For work that crosses the border between two Guilds: [RFC-0001](0001-protocol.md) §3.2, §6.2, §6.3, [RFC-0002](0002-single-guild-broker.md) §3, §4, §5.1, §5.3, §7, [RFC-0005](0005-publication-checks.md) §4 (who makes the check), and [RFC-0006](0006-likelihood-audits.md) §3. Where they differ, this document wins.
- **Scope:** How two Guilds lend each other compute although neither can look into the other's broker

---

## 1. Problem Statement

RFC-0001 describes a peering agreement with a trust score, a credit limit, and a list of primitives. That is enough for a simulation in which one process holds both ledgers. Two real brokers have different operators. Each sees only its own database, and each can lie to the other. RFC-0001 leaves open:

1. **Who talks to whom?** A worker could travel to the other broker, or the brokers could pass shards on.
2. **What is the word of a foreign member worth?** A Guild vouches for its members, but nobody outside can tell whether they exist. One person with a broker can invent a hundred.
3. **Who decides that work was good?** The Guild that says so is the one that has to pay for it.
4. **What happens if it never pays?** There is no court, and no token to seize.
5. **Who keeps results open?** The escrow lies with the Guild that wants the results.

In this document, the **requesting Guild** is the one whose member submitted a job, and the **working Guild** is a peer whose member runs a shard of it. Two peers are usually both at once, for different jobs.

---

## 2. Principles

1. **A Guild is one participant.** Wherever a rule counts participants, all members of a peer count as one.
2. **Nobody can be made to pay, only be left.** Every rule here limits what a Guild can lose before it notices, and lets it stop without asking anyone.
3. **Members stay at home.** A member deals with the broker of their own Guild and nobody else.
4. **People have the last word.** A broker can stop working with a peer by itself. Only an operator can let it go on.

---

## 3. Peering

Each broker has an Ed25519 key of its own. Two operators who want to work together exchange their public keys the way members do with their operator, and each adds the other to the configuration:

```toml
[[peers]]
domain = "guild.uni-circle.example"
public_key = "ed25519:…"
broker = "https://hearth.uni-circle.example"  # only needed to work for them
credit_limit_ncu = 50.0                       # how much they may owe us
max_open_shards = 16                          # how much of our work they may hold
primitives = ["rl.rollout", "data.synth", "eval.shard"]
```

- No work is passed on until both have done so. A Guild that has added a peer lets it read the jobs that are open to peers, even if the peer has not done the same.
- Peers know a Guild by its key. Only `hearthd peer key` creates one, if there is none, and prints the public part. Everything else that needs a lost key fails, instead of going on with a new one that nobody knows.
- `hearthd` refuses fields that it does not enforce yet, so that nobody relies on a limit that does not exist.
- An operator ends a peering with `closing = true`. No new leases are granted or taken then. Those that exist are promises, so results still arrive and get paid. `hearthd peer list` shows how many are left. Wait for `open_shards`, `working`, `pending_publications` and `publication_cases` to reach zero. Check with the other operator that both Guilds have their final signed accounts before removing the entry.
- A broker refuses two peers with the same domain or key, and one with its own. What it knows about a peer is kept under the domain. It outlives the entry, and a change of the key.
- Each Guild decides alone how much the other may owe it. This replaces the common `bilateral_credit_limit` of RFC-0001. A large lab and a circle of three friends can afford to lose different amounts.
- Set `credit_limit_ncu` and `broker` to let the broker ask this peer for work. The limit must be finite and nonnegative. Zero allows work to repay a debt. With no limit in the file the broker makes no such requests on its own.
- A list of `primitives` limits new leases in both directions. It has to name at least one kind of work. Leaving it out allows all kinds. It does not hide jobs or change an existing lease.
- A Guild whose broker cannot be reached from outside can work for others, but others cannot work for it. They never get to repay their debt, so this ends at the limit unless its operator forgives it (§6.2).

---

## 4. The Way of a Shard

```text
  requesting Guild                               working Guild
 +----------------+                           +----------------+            +--------+
 |     broker     |  output, receipt          |     broker     |  the same  | worker |
 |                | <------------------------ |                | <--------- |        |
 |  audits, owes  | ------------------------> | checks, copies | ---------> |        |
 +----------------+  lease, account           +----------------+            +--------+
```

The broker of the working Guild stands in between. It asks for a lease in the name of one of its workers and passes the lease on. The worker notices no difference and needs no new version. Its receipt already names the worker and their Guild and is signed with their key, so nobody can change it on the way.

A worker who travels to the other broker would save the detour. But then only the worker and the other Guild would know what was delivered, and their own Guild would have to believe one of them. This way, it knows what it is owed and has a copy of everything its members wrote.

### 4.1 Which Shards

A Guild lends nothing to a peer that is `closing` (§3) or has three open cases (§5.2). Any other peer may write a shard only if all of these hold:

1. The manifest says `scheduling.peers = true`, and the job is not cancelled. The default is `false`, because audits of a peer's work cost the requester more (§5.2).
2. The job is audited by **likelihood**. A rerun compares bytes that only the same hardware can produce, so the other Guild could not check the verdict. A manifest that asks for both `peers = true` and a rerun is invalid.
3. At least three of its own members without an open case, not counting the requester, asked for work within the last day and could score this shard. They offered a runtime of the job, its primitive, and enough memory, all for one machine, and a small machine does not hide a large one that asked on the same day. If the large one falls silent, the small one counts from the next time that it asks. Nor have they had their try at this shard: whoever lost a verdict on it, or gave up scoring it, is not asked again (RFC-0006 §3), even if they did so for another Guild. An audit of what a peer wrote takes two of them, and a third one if they differ (§5.1). With only two, one who lies could keep every audit from coming to a verdict.
4. The peer holds fewer than `max_open_shards` leases, for texts and scores together. Results that are not decided yet count as well. Otherwise a fast peer could deliver more than the Guild can check in time.
5. The requester can pay for the shard and for two scores. At home, an audit may go beyond the overdraft limit (RFC-0002 §3), but most results of a peer are audited. The broker reserves all of it until it is known whether the result is audited, or until the audit is over. Otherwise honest work could be lost because nobody can pay for looking at it.
6. The worker is not a member of the requesting Guild under the same handle, in upper or lower case, or the same key. Members work under their own name. Otherwise a requester could run their own job from the other side and turn a debt here into credit there, or a peer could claim the name of an honest member to keep them away from an audit.
7. The shard has not started over because members contradicted a text of this peer, or each other about it (§5.1, point 5). Otherwise the peer could try again until only an accomplice among the members is awake.

Before a peer scores the text of a member, points 1, 2, 4, and 6 hold as well, and so does point 3, without counting whoever wrote the text. With fewer members, a peer that lies could end a shard that they would have settled among themselves, or keep its writer waiting for two more days. Without point 4, it could hold the texts of all audits at once, for two hours each. Point 5 needs no second look, because the price of the scores has been reserved since somebody began to write.

If a peer gave up more texts of a requester within the last day than it scored, by the number in RFC-0002 §4 (three by default), it gets no more of them to score, but may still write. A score that lost its verdict makes up for nothing. Without this rule, a peer could hold up every audit. With it, it can still delay up to `max_open_shards` texts of each requester within a day, by two hours each. The rule looks at each requester alone. Otherwise one of them, or whoever writes for them, could hand in texts that nobody can score, and keep an honest peer away from those of everybody else. Members have no such limit, because each of them has only a few leases at a time, and the operator knows them.

The limits of RFC-0002 §4 for whoever gives up shards count the whole peer as one worker, and so do the rules about who has already written or scored a text (RFC-0006 §3). If a job is not open to peers, they are not among those who could take over. `max_open_shards` takes the place of the limit on leases for each worker.

#### 4.1.1 Count the requesting Guild's available auditors

An operator can inspect point 3 locally for one existing job and one
shard in the primary phase. Run `hearthd peer audit-pool JOB --shard N`
with the requesting Guild's configuration. Expose this command and
`audit_pool_version` 1 in the complete help. This is a diagnostic for
the original Guild queue. Do not count a private rehearsal, an invitation,
a machine, a signed roster entry or a foreign member as a home auditor.

Read an existing database of the current schema in a single read-only
transaction. Do not open a broker, change its state, make a key, sweep
leases, contact a peer or reserve anything. Bind the job to this domain
and requester. Require an open job accepting peers with likelihood audits.
An absent job or shard, a closed job, another phase, an incomplete record
or an incompatible schema yields no positive answer.

Use the same offer window, approved runtime set, primitive, memory
requirement, requester exclusion and deduplication as lending. An offer
at exactly one day old has expired. Ignore future offers. Apply the
same per-shard exclusions as lending, including prior work through a
peer. Apply them once per member. A result can change with the next poll.

Return only the observation time, shard index, required count, distinct
eligible count and the shortfall, with an explicit indication that no
assignment has been authorized. Never return handles, keys, worker
details, offers or job contents. Offer version-one JSON on request.
An insufficient count is a successful observation. Missing evidence
must not look like an empty pool. Treat this snapshot as local and
private. It neither proves independent people nor certifies consent,
connectivity, credit, scheduling, or the rest of §4.1. Lending rechecks
all conditions during its own transaction, regardless of this result.

For a two-way exercise, reverse roles and repeat for every shard.
Check the result against actual primary lease decisions at the threshold
and just below it, after losing an auditor, and across two shards with
different histories. A successful check in one direction says nothing
about the other.

### 4.2 What the Working Guild Checks

It does not trust a job because it came from a broker. It looks at a job **before** it asks for a lease, since giving one back counts as a failed attempt. It fetches the list of open jobs and the manifest of each one, and accepts a job if

- the manifest is valid (RFC-0001 §5 and §6), so it names an open license and a public target,
- it is open to peers and names the other Guild, and the requester is a member there and signed it,
- the job ID follows from it, so there are no two manifests under one ID,
- the peering allows the primitive and there is no open publication case against this Guild (§7),
- at least one of the runtimes is on its **own** list of approved ones, and the price is within its own bounds,
- and it can read the expected answers from the dataset, if there is a verifier.

The other broker can say what it wants. Its answers are limited in size, and each visit in time. People see text from it only without control characters.

It then asks for leases of these jobs only, offers only the runtimes it has approved, and names the highest quote that its limit allows (§6.2). It also names the version of the rules that are part of `hearthd` and not of a runtime, such as how probabilities become a score (RFC-0006 §2). If the versions differ, the request is refused. Otherwise honest scorers would seem to disagree.

For every lease, it checks that workload, items, and quote are those of the manifest, and that the worker offered the runtime. A lease ID has 32 lower-case hexadecimal digits. A worker names only the lease, so that ID must be free at home, even among the leases of other peers. The working broker never gives a conflicting ID back over the wire. It might release somebody else's lease.

The working broker keeps the signed manifest, the lease, and the expected answers for its shard. An output must fit both brokers' limits. Before it passes on a result, it checks the output as the requesting Guild will (RFC-0004 §3), so an honest mistake ends at home. For a score it checks the digest of the text it received before letting a worker read it. Knowing a digest is no proof that the peer has the text.

### 4.3 Who Goes First

A broker looks for work at home first. It asks its peers only if it has nothing for this worker, and starts with the one its Guild owes the most. A member's job may have to wait until a worker has finished a shard for a peer, but never behind other work of peers. Debts are worked off by whatever would be idle.

The debt for this order is how much this Guild could take with a credit limit of zero (§6.2). Work already in hand counts. So a Guild that has worked off its debt does not go first forever. The broker checks again for local work before passing a foreign lease to a worker. Both kinds of lease count against the same limit per worker.

### 4.4 Messages

Brokers sign requests to each other like members do (RFC-0002 §7), with their domain in place of a member ID. All requests go from the working Guild to the requesting one.

Answers to a peer are signed as well, with the key of the broker, over the signature of the request, the status, and the digest of the body. An answer therefore fits one question, and nobody on the way can invent a job or a lease. A copy of a request takes no second lease (RFC-0002 §7.1). An operator who entered the wrong key notices with the first answer.

Refusals are signed in the same way. Otherwise somebody on the way could tell a broker that a result came too late, and honest work would disappear. But a signed refusal has to mean that the broker looked at this request and said no. So these stay unsigned:

- **Whatever the broker refuses before it has checked the signature and the timestamp.** Somebody could alter a request on the way and leave its signature as it was. A signed refusal of that would pass for the answer to the real request.
- **A request that the broker remembers, if a copy came first or it took too long to arrive** (RFC-0002 §7.1). The copy may have succeeded.

Outputs and receipts are repeatable under RFC-0002 §7.1. A broker accepts the same output while the lease is running. A later refusal of an upload says nothing about an earlier upload or its receipt. The same receipt from the holder succeeds again, even after the verdict.

Only a signed refusal with a status below 500 is a decision. Everything else counts as no answer: not only an unsigned refusal, but also an unsigned success, an answer that is too long to check or that the broker cannot read, and an internal error of the other broker. The operator gets to see the reason, because a wrong key or a wrong clock is the likely cause. But a broker gives up neither a lease nor a result for it. It asks again, or looks at the account (§6.1).

A decision is also only about its own request. A broker does not renew a lease once it has the receipt, so a refusal of that says nothing about the result. Whether a result counts is up to the answer to its receipt, or to the account.

| Request | Difference to RFC-0002 |
| :--- | :--- |
| `GET /v1/jobs`, `GET /v1/jobs/{job_id}` | A peer sees only jobs with `peers = true`. Any other looks like one that does not exist. The list has at most 1,000 jobs, none of them closed or cancelled. It takes turns between requesters, so that nobody can hide the jobs of others behind many cheap ones. Once a job has closed, its status also lists the SHA-256 and the size of each verified output (§7). |
| `GET /v1/jobs/{job_id}/manifest` | New, for members as well. The manifest as submitted, its signature, and the identity of the requester. |
| `POST /v1/leases` | A peer adds the `worker` with handle and public key, the `jobs` it accepts, at most 1,000 of them, the highest quote, and the version of the rules. The lease says how large an output may be. A broker refuses a larger one before it has checked who sent it, so that refusal is not signed. |
| `/v1/leases/{lease_id}/…` | None. Only the peer that got a lease may use it. |
| `GET /v1/account?after={number}` | New. The account with the entries after this one, see §6.1. An answer has at most 1,000 entries, and fewer if they are long. The account that it signs ends with the last of them, so a peer asks again until there is no new entry. |

In the status of a closed job, `verified_outputs` is a list of `{shard_index, sha256, size}` in increasing shard order. Sizes count bytes. The list is empty if nothing was verified. It is absent while the job is open. Shared jobs have at most 100,000 shards so the list fits in a 16 MiB answer. If there is a publication claim, `reported_at` says when it arrived.

The broker does not ask for a proof that the worker exists. If they do not, nobody can sign their receipt, and the lease lapses like any other that a peer gives up.

A worker sends its output and receipt to its own broker. Its success means that the broker has the result on file. The broker records the delivery before sending even the output. It keeps a copy and retries interrupted transfers, including after a restart. Only the receipt or the account can settle whether the other broker took the result.

The handles of workers become known to the other Guild, because everyone who acts in Hearth has a name. Operators should tell their members so before they add a peer.

---

## 5. Audits

### 5.1 Who Scores

RFC-0006 §3 applies, with these rules for jobs that are open to peers. A score is **independent** if it comes from a member of the requesting Guild who did not write the text. A member who had a shard for another Guild before stays the same person, by handle or by key: they do not score what they wrote, score a text twice, or get the shard again after they lost a verdict on it or gave up scoring it. Otherwise honest members could be left without a verdict, although everybody tells the truth.

1. **Only members of the requesting Guild score the text of a peer.** Somebody can be a member here and run a Guild elsewhere. With one score from each side, they could have any text accepted.
2. **A peer may give the first or the second score of a member's text.** After that, only independent scores follow: neither another peer nor the writer gives one. So one of the two scores that decide is always independent. A peer cannot approve the text of an accomplice, whether alone, with other peers, or together with the writer.
3. **The score of a peer can confirm a text, but not blame anyone.** If a peer wrote or scored a text, it takes two independent scores to refute it or to outvote a scorer. Otherwise a member with a Guild of their own could refute honest texts, or the writer and an accomplice could blame whoever told the truth.
   - If a verdict would blame somebody and needs the score of a peer for that, or if the shard would fail because of it, this score is set aside. The shard goes on with the others and waits for another independent score.
   - If two independent scores decide in the end, they also decide about the one that was set aside. If one of them agrees with it, it is paid. Otherwise its Guild is outvoted. If they do not decide, it is neither paid nor blamed.
   - This happens at most once for each text, so a verdict can take five audit windows instead of three.
4. **Nobody else scored in time.** RFC-0006 accepts a text without a score as unaudited. If there is one score, it decides whether the text is accepted or the shard fails.
   - A score from a peer does not count alone, and is not paid. The text is treated as if it had none. A peer could otherwise make the shard of an honest member fail, or have an invented text accepted whose writer has an open case (RFC-0002 §5.3).
   - A text from a peer is accepted only if a member without an open case has scored it and it fits. Otherwise it is not paid, and the shard starts over. If it were accepted, somebody could hand in invented text whenever the scorers of the other Guild are asleep.
5. **Members do not agree about the text of a peer.** RFC-0006 lets the shard fail if the scores contradict each other and nobody can say who is right. If a peer wrote the text, the shard starts over instead, or one member who lies could end every shard that a peer works on. Nobody is paid or blamed, but what waited for this verdict is audited (RFC-0002 §5.3), and the broker tells the operator. As at home, this also holds if one of two scores that differ is from a member with an open case. The same holds if there is only one score, from a member without an open case, and it says that the text does not fit.
6. If a shard starts over, members without an open case who scored the last text may score the next one, even if it is the same. Otherwise an accomplice only has to hand it in again to get rid of an honest scorer. But whoever was asked to score a text does not write the next one, unless the text was refuted (RFC-0006 §3). In a small Guild, nobody may be left to write it. The shard then waits for somebody new, or until the requester cancels the job.
7. If a job is cancelled, what peers hand in is still audited like before, texts and scores, and the job closes once that is decided. Otherwise a cancellation would tell a peer that nobody will look, or leave it unpaid.

### 5.2 How Often

RFC-0001 raises the trust in a Guild by 0.01 for each verified shard and lowers it by 0.25 for each wrong one. That does not work, because most verified shards were never looked at. Whoever stays honest until the trust is full, and invents a text only then, is never stopped.

A broker therefore keeps no score. It adds up the NCU for which texts of this peer have passed an audit with two scores, and audits

| Result of a peer | Share that is audited |
| :--- | :--- |
| Its price is more than 1/50 of that sum | all |
| Any other | the job's `spot_check_rate`, but at least 10 % |
| A **case** is open against the peer | all |

As within a Guild, results count in the order in which they were handed in (RFC-0002 §5.3), so a peer cannot hand in a lot of invented text before the first verdict. If all shards have the same price, the first 50 results are audited. If prices differ, nobody can earn trust with cheap shards and spend it on expensive ones.

If an audit refutes a text of a peer, or if a scorer of a peer is outvoted, the broker

1. opens a case and tells its operator,
2. takes no more work from this worker, by Guild and handle, because another Guild may vouch for somebody else under the same handle,
3. marks what it has accepted from this worker without an audit in the status of the jobs, because that may be invented as well,
4. and, if it is the third open case, grants the peer no more leases. What nobody has begun to look at starts over at once, as at home (RFC-0002 §5.3).

A second mistake of the same worker does not open another case. An honest Guild with one cheat among its members gets one case, and has time to act. A case stays open until the operator closes it, and closing it sets the sum back to zero. `hearthd peer cases` lists what members contradicted, and `hearthd peer close-case` closes the case of one worker. An honest worker is refuted about once in a million audits at most (RFC-0006 §2.3), so a case means a cheat, a broken machine, or a bug. In all of them, somebody should have a look.

This is how both rules fare against a peer that hands in 5,000 shards of the same price, in 3,000 simulated runs each. The first one starts with full trust and audits 5 %. The second one audits 10 %, no operator does anything, and every invented text comes from another worker:

| The peer invents… | RFC-0001: stopped after | invented texts accepted | This RFC: stopped after | invented texts accepted |
| :--- | ---: | ---: | ---: | ---: |
| everything | 87 | 110 | 3 | 0 |
| every second text | 373 | 254 | 6 | 0 |
| one in five, at random | in half of the runs | 695 | 14 | 0 |
| one in fifty, at random | never | 95 | 156 | 3 |
| only while it is trusted | never | 2,115 | never | 9 |

"Stopped after" is the median, and the other numbers are averages. The last row is the most that is left to gain: about 9 invented texts until the first audit finds one, and at most 28 in 95 % of all runs. After that, everything is audited until a person decides otherwise. All of this assumes that audits come to a verdict. §9 says when they do not. At the highest price that is not always audited, 9 texts are worth 18 % of what the peer has honestly earned under audits, and 28 are worth 56 %.

Members have cases as well (RFC-0002 §5.3). They do not have to earn trust first, because the operator vouches for them.

**What it costs.** The requester pays for audits, as always. If shards have 1,024 completions or more, an audit costs at most three quarters of a shard (RFC-0006 §3.2). A shard that is always audited then costs up to 1.75 times its price, and one that is audited in 10 % of all cases 1.075 times. In shards of up to 384 completions, an audit costs as much as writing them twice, so they are not worth sending to a new peer. The estimate for the escrow does not include this. If a score was set aside and turns out to be right, the requester pays for it as well, although it was not reserved in advance.

The members of the requesting Guild do all the scoring of what a peer wrote. As long as everything is audited, a peer therefore saves them only a quarter of the work if shards have 1,024 completions, and less if they are smaller.

### 5.3 Checking a Verdict

The requesting Guild decides, and it is the one that has to pay. So it has to show its evidence: the receipts with the scores, and which completions they are about.

The working Guild has the text. Its operator can repeat the check with an approved runtime of the job. Scores on different machines agree within the limits of RFC-0006 §3.

```bash
hearthd peer check <lease>
```

The command reads the saved lease, signed job, text, receipt and account. It uses the runtimes and memory in `worker.toml` or the file named by `--worker`. It can fetch a missing model or dataset. It needs no connection to the peer. It checks the signed account up to its last entry, even if the peer has since been removed. An entry without evidence still belongs in the account (§6.1). It cannot justify a verdict.

A refutation needs two independent signed scores, or three if both of the first two agree with the tie-break. Only the deciding scores are in the account, in order. They must name this job, shard and output. The sample must be possible under RFC-0006 §3.1. For a scoring lease it must also match the lease. The account binds the places to the scores. A scorer's own receipt does not name the places. The working Guild cannot check who controls the other Guild's member keys. A scoring lease omits the writer's identity. Only the requesting broker can check that the writer did not supply a deciding score.

The command compares each named score against its own at the same place. It repeats the verdict on those places alone.

- For a text, all deciding scores must refute it. The check asks whether the new scores refute it too.
- For a score, the member's original scores must disagree with every deciding set. The check asks whether they disagree with the new scores too. The text itself may fit the model either way.

If the evidence or the repeated verdict disagrees, the operator should question the verdict. The check cannot say who is to blame. It also scores the rest of the shard. It gives the ranks of the named scores and the greatest evidence any set of that size could give, ignoring the token limit. These figures describe how unusual the choice was. They cannot prove that the sample was random. Of 1,320 honest completions that a 7B model wrote for RFC-0006 §5, the 128 with the worst luck reach an evidence of 5.0 together. It takes about 14.5 to refute a text.

Nothing happens automatically at home. If it did, a hostile Guild could have the members of others stopped by refuting what they wrote.

---

## 6. Accounts

### 6.1 Who Owes What

The requester pays from their own balance, and the worker is credited by their own Guild. A result is paid as soon as it is verified, and so are the scores that turned out to be right, as in RFC-0002 §3. In between, one Guild now owes the other. For each peer, a broker keeps an account of what its own Guild owes, and signs it:

```json
{
  "debtor": "guild.tokyo-oss-lab.example",
  "creditor": "guild.uni-circle.example",
  "number": 118,
  "total_ncu": 23.6,
  "digest": "…",
  "entries": [
    {"number": 118, "lease_id": "…", "outcome": "paid", "ncu": 0.2}
  ],
  "signature": "ed25519:…"
}
```

- Each lease for which a receipt arrived gets one entry, once it is decided: `paid`, `refuted` with the evidence (§5.3), or `unpaid` with a reason. A score that lost its verdict is `refuted` as well.
- `total_ncu` is the sum of all that was ever paid and never falls. `digest` is the SHA-256 of the previous digest and the new entry, so it stands for all entries since the first. An account without entries has the number 0 and a digest of 64 zeros. The signature covers everything but the list itself. Both are encoded like everything that Hearth signs (RFC-0002 §7), and the reference is `accounts.rs` in `hearth-core`.
- The latest account replaces all earlier ones. A message that is lost, late, or arrives twice does no harm. The working Guild keeps all entries and the latest signature, so a broker that was restored from an old backup can be shown what it signed and go on from there.
- The working Guild checks the signature, digest and total before accepting a page. A second entry for the same lease from this peer, even on another page, invalidates the whole page. A page may repeat a known part. Its entries must still be consecutive and end at the signed number. A copy of the same entry at the same number pays nothing twice.
- The working Guild saves the page and credits its members in one transaction. It pays the quote from its own record of the lease for each new `paid` entry for a result it delivered. It never takes the amount or the name of the member from the peer. Other entries stay in the account as well. They give nobody credit, open no cases at home and cannot be used to pay a later lease.
- `hearthd peer sync <domain>` asks for pages from the last saved number until there is nothing new. A visit accepts up to 64 MiB of account replies in five minutes. An interruption leaves complete pages on file. Run the command again to continue from the last one. `hearthd peer account <domain>` prints the saved account, including all entries and the key that verified the latest signature. It needs no connection.

### 6.2 The Limit

Before it asks a peer for a lease, the working Guild adds up

- the quotes of all results that it ever delivered to the peer, **whether they were paid or not**,
- and those of the leases it holds,
- minus what it owes the peer itself, according to its own account,
- and minus what its operator has written off.

The debt is the exact `total_ncu` on this Guild's account. It may differ slightly from a sum rounded for display. The broker never rounds it up to make room for a lease.

What is left up to `credit_limit_ncu` is the highest quote that it accepts. It checks again when it records the lease, because another worker may have taken some of that room in the meantime.

The working broker records the delivery before it sends the result. If the answer is lost, the quote still counts. A signed refusal of the receipt with a status below 500 ends the wait for a verdict. It does not release the quote. Only a lease given back or lost without a delivery frees the room again. The peer's own account never enters this calculation.

This one rule covers all ways not to pay. A Guild that signs nothing, refuses receipts, calls honest work invented, or never decides reaches the limit just as if it had signed for everything. No deadline is needed, and nothing can be gained by waiting for one to pass.

Honest peers lose a result now and then as well, because a lease ended a second too early. These add up slowly. The operator can write them off, or forgive a debt that the other Guild has no chance to work off:

```bash
hearthd peer write-off guild.uni-circle.example 12.5
```

Only delivered work can be written off. The amount must be positive and fit what is left after subtracting this Guild's own debt and earlier write-offs. A write-off changes only what the working Guild counts. The broker refuses it if rounding would change its amount. Both signed accounts and all member balances stay as they were.

### 6.3 What a Guild Can Lose

| As the… | It can lose | At most |
| :--- | :--- | :--- |
| working Guild | work that is never paid, or credit that it gives a member because a hostile Guild praised invented work | `credit_limit_ncu`, until the operator writes something off |
| requesting Guild | NCU that its requesters paid for invented texts, and artifacts that contain them | in 95 % of all cases, 56 % of what the peer has honestly earned under audits (§5.2) |

The two add up, because a debt for an invented text looks like any other. A limit should be an amount that the members of a Guild can do without.

### 6.4 Why This Is Not a Currency

- **Debts cannot be passed on.** A Guild cannot pay a third one with what a second one owes it, and a broker does not lease shards of a peer to other peers. Otherwise NCU would move between Guilds like money.
- **There is no exchange rate.** One NCU here is one NCU there. If prices differ too much, the limit bounds the damage, and the operators can talk.
- **A debt does not decay,** and what members earned with it does, as in RFC-0001 §4.2. The claim of a Guild is no balance. It cannot be spent, and all it does is to stop further lending.

---

## 7. Open Results Across Guilds

Results are published under an open license, or the escrow is forfeited. A Guild cannot see whether another one really holds an escrow, or whether its requester exists. It therefore looks at the results itself:

1. When a job closes, the working Guild fetches the list of verified outputs. All texts of its members that were paid have to be in it.
2. Once the publication is reported, it makes the check of RFC-0005 §4 itself. It also compares each part of the published file with the list. The file then contains the work of its members and nothing that was not listed. Where the broker cannot look, such as on Zenodo, its operator has to.
3. It opens a case against the requesting Guild if a text is missing from the list, if the file differs from it, if the job is not published by its deadline, or if it is not even closed 90 days after the first result was delivered. The 90 days do not start again with later results, or a single shard each month would keep a job open forever. A job without a verified shard has nothing to publish.
4. While such a case is open, it accepts no other jobs of this Guild (§4.2). These cases are counted apart from those of §5.2.

The working broker starts the clock when it records the first delivery, even a score. It keeps the first list. A paid text has to match the digest at its own shard number, even if the payment arrives later. A score is not part of the file.

The broker follows deliveries through its relay. An application that carries leases itself and uses only the accounting calls (`hold_foreign_lease` and `record_delivery`) must keep the signed manifest and outputs and make these checks itself.

The broker must see a closed job within 90 days. Once it sees the list, it allows at most the publication window in the signed manifest. An earlier deadline in the status holds. Neither silence nor a later answer extends either limit. If a deadline passes while a status is still due, the broker pauses new work for the peer until it can decide whether a report arrived in time. Only a poll sent after the deadline can show that no report arrived in time. A failed final status request leaves the decision pending. The broker can still check a timely report or correction after the deadline. It retries when the host cannot answer. A different file opens a case at once. Other faults, such as a private repository, can be corrected until the deadline.

Only the operator can close a case. Removing a peer or changing its key does not close it. Finish checking publications before removing the peer.

The working Guild also has a copy of everything that its own members wrote, and the license in the signed manifest allows it to publish that. Nobody can use the members of another Guild and keep their work to themselves.

---

## 8. What Each Side Could Gain

Each entry is an attack to test, together with the honest case next to it.

| | By staying silent | By holding on to work | By handing in something broken |
| :--- | :--- | :--- | :--- |
| **Requesting Guild** | It never signs. Everything delivered counts toward the limit (§6.2). | It never decides, or never closes the job. The limit holds, and after 90 days there is a case (§7). | It refutes honest text. The scores can be computed again (§5.3), and the limit holds. |
| **Working Guild** | It takes leases and lets them lapse. The limits of RFC-0002 §4 count it as one worker, and `max_open_shards` bounds the rest. | The same. A lease ends after two hours. | Invented text, perhaps after cheap honest ones, or in a cancelled job: §5.2, §5.1. Wrong labels or shape: the receipt is refused. |
| **Member who scores the text of a peer** | The text is not accepted when the window ends, and the shard starts over (§5.1). | The same. | One of them cannot have a text refuted. If two others contradict them, there is a case, as at home. If they are the only one awake, they are paid only if they say that the text fits, so they gain by saying so (§9). |
| **Scorer from a peer** | Whoever gives up a score is not asked again (RFC-0006 §3), and neither is anybody else from this peer. If an accomplice is a peer or has an open case, their text is not accepted when the window ends (§5.1). | The same. `max_open_shards` bounds how many texts wait for the peer at once, and if it gives up too many of a requester, it gets no more of theirs (§4.1). | Its score decides nothing alone and cannot blame anyone (§5.1). It takes the place of the writer's, so a dispute needs one more member. If outvoted, it is not paid, and there is a case. |
| **Requester** | They do not publish. The working Guild notices by itself and has its copies (§7). | They run out of credit. Audits are paid for in advance (§4.1). | They run their own job from the other Guild: refused under their own name (§4.1). |

---

## 9. What This Does Not Prevent

- **Lies up to the limit.** A Guild can take work worth `credit_limit_ncu` and disappear.
- **Credit for a friend.** The owner of a Guild can give its leases only to an accomplice in another one, praise invented work, and repay the debt with real work of their own. The owner has worked, and the accomplice has the credit. Each round is bounded by the limit, but there can be many. This comes close to a transfer of NCU, which Hearth does not want, and somebody could sell it. `hearthd peer list` therefore shows how much each member has earned from each peer, so that the operator can see it. See also question 1.
- **A member with a Guild of their own.** They can score what their Guild wrote. If no other member scores it for a whole day, that is enough to have it accepted, but not to earn trust (§5.2). If only one other member does, nobody can say who is right: the text is not paid, whether it is honest or not, and there is no case. Two members together can have anything accepted, as at home. A member and their Guild also count as two when they give up a shard, so they can make it fail alone. At home, that takes two members (RFC-0002 §4).
- **Credit that waits.** A peer can take shards and never hand them in. Until its leases end, the requester cannot spend what is reserved for them (§4.1, point 5). The limits on giving up apply to each job, so the peer can go on with the next one. `max_open_shards` bounds this. The operator can lower it, or end the peering.
- **Members who write but never score.** They count as long as they ask for work (§4.1, point 3), because nobody knows whether they will score the next text. If all of them are like that, a peer works for nothing until it reaches its limit (§6.2). One that has earned trust before can invent texts all that time: those that the dice pick are not paid, but the others are accepted, and there is no case.
- **A text that is handed in twice.** If only one honest member scores the text of a peer in time, somebody who contradicts it can pass it on to a Guild of their own, which hands it in again and is paid for it. The same text alone proves nothing, because honest workers with the same hardware write the same one (RFC-0006 §3).
- **Several Guilds with one owner.** Each of them has a limit, and earns trust of its own. Whoever adds a peer should know who runs it, as with members.
- **A borrowed name.** A Guild can work under the handle or the key of somebody who joins this one later. They then do not score those texts. They still get everything else.
- **A requester with a second name.** Under another handle in another Guild, they can run their own job. This moves what they may overdraw at home to the other Guild, once.
- **A few cheap texts in a large shard.** A sample misses them as often as at home (RFC-0006 §3.1).
- **Useless jobs.** A peer can ask for work that nobody needs, as long as it is published. It has to repay it all the same.
- **Debts in a circle.** If A owes B, B owes C, and C owes A the same amount, all three reach their limits although nobody is behind. This follows from §6.4. The operators can write it off.
- **Attacks by whoever runs one's own Guild.** The operator of a broker controls the balances of its members.

---

## 10. Open Questions

1. **Names:** Should a lease be granted to the working Guild without the name of the worker, so that nobody can choose who earns from it? The rules about blocked workers and members of both Guilds would then need another place.
2. **Earlier results:** Should the broker audit what it has accepted from a worker who turns out to have cheated? Scoring 250 results of 0.2 NCU can cost 37.5 NCU, which is more than a requester may overdraw by default.
3. **Keys:** Operators exchange keys by hand. Should a broker also find the key of a peer at `https://<domain>/.well-known/hearth`, so that a name proves something?
4. **Prices:** Without a benchmark (RFC-0001 §4.1), two Guilds may value the same work differently. When does that become worth an exchange rate, and can there be one without a market?
5. **Bad news:** Should a Guild tell its peers about a member it expelled, or a requester who never published? It would help honest Guilds, and give hostile ones a way to defame people.
6. **Debts that nobody can repay:** A Guild that only helps others will be owed more and more. Is it enough that its operator can forgive it?
7. **Training:** `train.local_step` has no audit that another Guild could check. What would its evidence look like?
8. **Downloads:** Workers and brokers fetch the models and datasets that foreign requesters name. Should a Guild limit how much, beyond the memory that a worker offers and `max_dataset_bytes`?
