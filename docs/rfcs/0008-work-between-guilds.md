# RFC-0008: Work Between Guilds

- **Status:** Draft. Implemented are the keys and the registration of peers (§3, without limits and `closing`), the three `GET` requests about jobs with signed answers and refusals (§4.4, without the list of verified outputs), and the checks of a foreign job (§4.2, without reading its expected answers). Shards do not cross the border yet, so the rules of §4.4 about copies, leases, and results have no code yet either.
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
- An operator ends a peering with `closing = true`. No new leases are granted or taken then. Those that exist are promises, so results still arrive and get paid. After that, the entry can go.
- A broker refuses two peers with the same domain or key, and one with its own. What it knows about a peer is kept under the domain. It outlives the entry, and a change of the key.
- Each Guild decides alone how much the other may owe it. This replaces the common `bilateral_credit_limit` of RFC-0001. A large lab and a circle of three friends can afford to lose different amounts.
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

A requesting Guild lets a peer write a shard only if all of these hold:

1. The manifest says `scheduling.peers = true`. The default is `false`, because audits of a peer's work cost the requester more (§5.2).
2. The job is audited by **likelihood**. A rerun compares bytes that only the same hardware can produce, so the other Guild could not check the verdict. A manifest that asks for both `peers = true` and a rerun is invalid.
3. At least two of its own members, not counting the requester, asked for work within the last day and could score this job: they offered a runtime of it, its primitive, and enough memory. It takes two of them to settle a dispute (§5.1).
4. The peer holds fewer than `max_open_shards`. Results that are not decided yet count as well. Otherwise a fast peer could deliver more than the Guild can check in time.
5. The requester can pay for the shard and for two scores. The broker reserves all of it until it is known whether the result is audited, or until the audit is over. Otherwise honest work could be lost because nobody can pay for looking at it.
6. The worker is not a member of the requesting Guild under the same handle or key. Members work under their own name. Otherwise a requester could run their own job from the other side and turn a debt here into credit there, or a peer could claim the name of an honest member to keep them away from an audit.

The limits of RFC-0002 §4 for whoever gives up shards count the whole peer as one worker. `max_open_shards` takes the place of the limit on leases for each worker.

### 4.2 What the Working Guild Checks

It does not trust a job because it came from a broker. It looks at a job **before** it asks for a lease, since giving one back counts as a failed attempt. It fetches the list of open jobs and the manifest of each one, and accepts a job if

- the manifest is valid (RFC-0001 §5 and §6), so it names an open license and a public target,
- it is open to peers and names the other Guild, and the requester is a member there and signed it,
- the job ID follows from it, so there are no two manifests under one ID,
- at least one of the runtimes is on its **own** list of approved ones, and the price is within its own bounds,
- and it can read the expected answers from the dataset, if there is a verifier.

The other broker can say what it wants. Its answers are limited in size, and each visit in time. People see text from it only without control characters.

It then asks for leases of these jobs only, offers only the runtimes it has approved, and names the highest quote that its limit allows (§6.2). It also names the version of the rules that are part of `hearthd` and not of a runtime, such as how probabilities become a score (RFC-0006 §2). If the versions differ, the request is refused. Otherwise honest scorers would seem to disagree.

For every lease, it checks that workload, items, and quote are those of the manifest, and that the worker offered the runtime. Before it passes on a result, it checks the output as the requesting Guild will (RFC-0004 §3), so an honest mistake ends at home.

### 4.3 Who Goes First

A broker looks for work at home first. It asks its peers only if it has nothing for this worker, and starts with the one its Guild owes the most. A member's job may have to wait until a worker has finished a shard for a peer, but never behind other work of peers. Debts are worked off by whatever would be idle.

### 4.4 Messages

Brokers sign requests to each other like members do (RFC-0002 §7), with their domain in place of a member ID. All requests go from the working Guild to the requesting one.

Answers to a peer are signed as well, with the key of the broker, over the signature of the request, the status, and the digest of the body. An answer therefore fits one question, and nobody on the way can invent a job or a lease. A copy of a request takes no second lease (RFC-0002 §7.1). An operator who entered the wrong key notices with the first answer.

Refusals are signed in the same way. Otherwise somebody on the way could tell a broker that a result came too late, and honest work would disappear. But a signed refusal has to mean that the broker looked at this request and said no. So these stay unsigned:

- **Whatever the broker refuses before it has checked the signature and the timestamp.** Somebody could alter a request on the way and leave its signature as it was. A signed refusal of that would pass for the answer to the real request.
- **A request that changes something, if a copy came first or it took too long to arrive** (RFC-0002 §7.1). The copy may have succeeded.

Only a signed refusal with a status below 500 is a decision. Everything else counts as no answer: not only an unsigned refusal, but also an unsigned success, an answer that is too long to check or that the broker cannot read, and an internal error of the other broker. The operator gets to see the reason, because a wrong key or a wrong clock is the likely cause. But a broker gives up neither a lease nor a result for it. It asks again, or looks at the account (§6.1).

A decision is also only about its own request. A broker does not renew a lease once it has the receipt, so a refusal of that says nothing about the result. Whether a result counts is up to the answer to its receipt, or to the account.

| Request | Difference to RFC-0002 |
| :--- | :--- |
| `GET /v1/jobs`, `GET /v1/jobs/{job_id}` | A peer sees only jobs with `peers = true`. Any other looks like one that does not exist. The list has at most 1,000 jobs, none of them closed or cancelled. It takes turns between requesters, so that nobody can hide the jobs of others behind many cheap ones. Once a job has closed, its status also lists the SHA-256 and the size of each verified output (§7). |
| `GET /v1/jobs/{job_id}/manifest` | New, for members as well. The manifest as submitted, its signature, and the identity of the requester. |
| `POST /v1/leases` | A peer adds the `worker` with handle and public key, the `jobs` it accepts, the highest quote, and the version of the rules. The lease says how large an output may be. A broker refuses a larger one before it has checked who sent it, so that refusal is not signed. |
| `/v1/leases/{lease_id}/…` | None. The peer that got a lease may use it. |
| `GET /v1/account?after={number}` | New. See §6.1. |

The handles of workers become known to the other Guild, because everyone who acts in Hearth has a name. Operators should tell their members so before they add a peer.

---

## 5. Audits

### 5.1 Who Scores

RFC-0006 §3 applies, with these rules for jobs that are open to peers:

1. **At most one score of a text comes from outside the requesting Guild or from the writer.** Two scores decide if they agree, so one of them is always from a member of the requesting Guild who did not write the text. A peer cannot approve the text of an accomplice or refute that of an honest member, whether alone, with other peers, or together with the writer.
2. If a peer wrote the text, its whole Guild is treated like the writer in RFC-0006: it may give the second score, but neither the first nor the third.
3. **Nobody scored in time.** RFC-0006 accepts such a text as unaudited. A text from a peer is accepted only if at least one member of the requesting Guild has scored it and it fits. Otherwise it is not paid, and the shard starts over. If it were accepted, somebody could hand in invented text whenever the scorers of the other Guild are asleep.
4. **Two scores differ, and nobody gives a third.** RFC-0006 lets the shard fail. If one of the two came from a peer, it is set aside instead, and the shard waits for another second score, this time from its own Guild. A peer could otherwise make the shards of a small Guild fail with wrong scores, and nobody could say who was wrong. If the two scores that decide in the end contradict the one that was set aside, its Guild is outvoted.
5. If a job is cancelled, what peers hand in is still audited like before, and the job closes once that is decided. Otherwise a cancellation would tell a peer that nobody will look, or leave it unpaid.

### 5.2 How Often

RFC-0001 raises the trust in a Guild by 0.01 for each verified shard and lowers it by 0.25 for each wrong one. That does not work, because most verified shards were never looked at. Whoever stays honest until the trust is full, and invents a text only then, is never stopped.

A broker therefore keeps no score. It adds up the NCU for which texts of this peer have passed an audit, and audits

| Result of a peer | Share that is audited |
| :--- | :--- |
| Its price is more than 1/50 of that sum | all |
| Any other | the job's `spot_check_rate`, but at least 10 % |
| A **case** is open against the peer | all |

As within a Guild, results count in the order in which they were handed in (RFC-0002 §5.3), so a peer cannot hand in a lot of invented text before the first verdict. If all shards have the same price, the first 50 results are audited. If prices differ, nobody can earn trust with cheap shards and spend it on expensive ones.

If an audit refutes a text of a peer, or if a scorer of a peer is outvoted, the broker

1. opens a case and tells its operator,
2. takes no more work from this worker, by Guild and handle, because another Guild may vouch for somebody else under the same handle,
3. marks what it has accepted from this worker in the status of the jobs, because that may be invented as well,
4. and, if it is the third open case, grants the peer no more leases.

A second mistake of the same worker does not open another case. An honest Guild with one cheat among its members gets one case, and has time to act. A case stays open until the operator closes it, and closing it sets the sum back to zero. An honest worker is refuted about once in a million audits at most (RFC-0006 §2.3), so a case means a cheat, a broken machine, or a bug. In all of them, somebody should have a look.

This is how both rules fare against a peer that hands in 5,000 shards of the same price, in 3,000 simulated runs each. The first one starts with full trust and audits 5 %. The second one audits 10 %, no operator does anything, and every invented text comes from another worker:

| The peer invents… | RFC-0001: stopped after | invented texts accepted | This RFC: stopped after | invented texts accepted |
| :--- | ---: | ---: | ---: | ---: |
| everything | 87 | 110 | 3 | 0 |
| every second text | 373 | 254 | 6 | 0 |
| one in five, at random | in half of the runs | 695 | 14 | 0 |
| one in fifty, at random | never | 95 | 156 | 3 |
| only while it is trusted | never | 2,115 | never | 9 |

"Stopped after" is the median, and the other numbers are averages. The last row is the most that is left to gain: about 9 invented texts until the first audit finds one, and at most 28 in 95 % of all runs. After that, everything is audited until a person decides otherwise. At the highest price that is not always audited, 9 texts are worth 18 % of what the peer has honestly earned under audits, and 28 are worth 56 %.

Members have cases as well (RFC-0002 §5.3). They do not have to earn trust first, because the operator vouches for them.

**What it costs.** The requester pays for audits, as always. If shards have 1,024 completions or more, an audit costs at most three quarters of a shard (RFC-0006 §3.2). A shard that is always audited then costs up to 1.75 times its price, and one that is audited in 10 % of all cases 1.075 times. In shards of up to 384 completions, an audit costs as much as writing them twice, so they are not worth sending to a new peer. The estimate for the escrow does not include this.

### 5.3 Checking a Verdict

The requesting Guild decides, and it is the one that has to pay. So it has to show its evidence: the receipts with the scores, and which completions they are about.

The working Guild has the text, and scores are the same on every machine. Its operator can have them computed again:

```bash
hearthd peer check <lease>
```

The command compares the named scores one by one and repeats the verdict with its own. If they differ, the verdict is wrong, whoever is to blame. It also scores the rest of the shard and says how unusual the named completions are, because the other broker could have chosen them. That alone would not have been enough so far: of 1,320 honest completions that a 7B model wrote for RFC-0006 §5, the 128 with the worst luck reach an evidence of 5.0 together, and it takes 14.5 to refute a text.

Nothing happens automatically at home. If it did, a hostile Guild could have the members of others stopped by refuting what they wrote.

---

## 6. Accounts

### 6.1 Who Owes What

The requester pays from their own balance, and the worker is credited by their own Guild. A result is paid as soon as it is verified, and so are the scores that decided, as in RFC-0002 §3. In between, one Guild now owes the other. For each peer, a broker keeps an account of what its own Guild owes, and signs it:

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

- Each lease for which a receipt arrived gets one entry, once it is decided: `paid`, `refuted` with the evidence, or `unpaid` with a reason.
- `total_ncu` is the sum of all that was ever paid and never falls. `digest` is the SHA-256 of the previous digest and the new entry, so it stands for all entries since the first. The signature covers everything but the list itself.
- The latest account replaces all earlier ones. A lost message does no harm, and a broker that was restored from an old backup can be shown its own signature.
- The working Guild checks digest and total, and then credits its member for each new entry that says `paid`, with the quote from its own record of the lease. Entries for leases that it does not know have no effect.

### 6.2 The Limit

Before it asks a peer for a lease, the working Guild adds up

- the quotes of all results that it ever delivered to the peer, **whether they were paid or not**,
- and those of the leases it holds,
- minus what it owes the peer itself, according to its own account,
- and minus what its operator has written off.

What is left up to `credit_limit_ncu` is the highest quote that it accepts.

This one rule covers all ways not to pay. A Guild that signs nothing, refuses receipts, calls honest work invented, or never decides reaches the limit just as if it had signed for everything. No deadline is needed, and nothing can be gained by waiting for one to pass.

Honest peers lose a result now and then as well, because a lease ended a second too early. These add up slowly. The operator can write them off, or forgive a debt that the other Guild has no chance to work off:

```bash
hearthd peer write-off guild.uni-circle.example 12.5
```

This changes only what the working Guild counts. The debtor still knows what it owes.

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

The working Guild also has a copy of everything that its own members wrote, and the license in the signed manifest allows it to publish that. Nobody can use the members of another Guild and keep their work to themselves.

---

## 8. What Each Side Could Gain

Each entry is an attack to test, together with the honest case next to it.

| | By staying silent | By holding on to work | By handing in something broken |
| :--- | :--- | :--- | :--- |
| **Requesting Guild** | It never signs. Everything delivered counts toward the limit (§6.2). | It never decides, or never closes the job. The limit holds, and after 90 days there is a case (§7). | It refutes honest text. The scores can be computed again (§5.3), and the limit holds. |
| **Working Guild** | It takes leases and lets them lapse. The limits of RFC-0002 §4 count it as one worker, and `max_open_shards` bounds the rest. | The same. A lease ends after two hours. | Invented text, perhaps after cheap honest ones, or in a cancelled job: §5.2, §5.1. Wrong labels or shape: the receipt is refused. |
| **Scorer from a peer** | Whoever gives up a score is not asked again (RFC-0006 §3). The text of an accomplice is not accepted when the window ends (§5.1). | The same. | Its score decides nothing alone, and cannot make a shard fail (§5.1). If outvoted, it is not paid, and there is a case. |
| **Requester** | They do not publish. The working Guild notices by itself and has its copies (§7). | They run out of credit. Audits are paid for in advance (§4.1). | They run their own job from the other Guild: refused under their own name (§4.1). |

---

## 9. What This Does Not Prevent

- **Lies up to the limit.** A Guild can take work worth `credit_limit_ncu` and disappear.
- **Credit for a friend.** The owner of a Guild can give its leases only to an accomplice in another one, praise invented work, and repay the debt with real work of their own. The owner has worked, and the accomplice has the credit. Each round is bounded by the limit, but there can be many. This comes close to a transfer of NCU, which Hearth does not want, and somebody could sell it. `hearthd peer list` therefore shows how much each member has earned from each peer, so that the operator can see it. See also question 1.
- **Several Guilds with one owner.** Each of them has a limit, and earns trust of its own. Whoever adds a peer should know who runs it, as with members.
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
