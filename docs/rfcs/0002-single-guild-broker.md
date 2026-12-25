# RFC-0002: Leases, Quotes, and Adjudication in a Single Guild

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0001](0001-protocol.md) §3.2, §5, §6. Where the two differ, this document wins.
- **Amended by:** [RFC-0005](0005-publication-checks.md) (reports and how they are checked), [RFC-0006](0006-likelihood-audits.md) (audits without the same hardware), [RFC-0008](0008-work-between-guilds.md) (leases and audits between Guilds)
- **Scope:** What one Guild's broker and workers must agree on before Guilds federate

---

## 1. Problem Statement

RFC-0001 says that brokers lease shards, workers earn NCU, and disputes go to a tie-breaker. It leaves open several points that a real daemon has to settle:

1. **Who sets the price?** Workers reported their own `ncu_claimed`, so a worker could name any amount up to the requester's overdraft.
2. **Who gets paid when credit runs out?** A requester could exhaust their credit while a shard was running, leaving finished work unpaid.
3. **Which runtimes may run?** A digest pins an image but says nothing about what is in it. A requester who may name any digest can run any code.
4. **How do CUDA and Apple Silicon share a job?** A manifest named one runtime, and an MLX worker cannot run a CUDA image.
5. **When does the publication clock start?** It started when the job was accepted, so slow volunteers could cost a requester their collateral.

---

## 2. Manifest Changes

`v1alpha1` stays unstable until the first tagged release. Unknown fields are rejected, so a misspelled or outdated field is an error instead of a silent default.

| Field | Change |
| :--- | :--- |
| `workload.runtimes` | Replaces `workload.runtime`. One to eight digest-pinned references that the requester considers equivalent. |
| `workload.dataset_items` | New. Number of items in the pinned dataset; determines the shard count. |
| `scheduling.ncu_per_shard` | New. Fixed price of one execution of one shard. |
| `scheduling.audit` | New, optional. How audits work; see §5.2. |
| `scheduling.allow_apple_silicon` | Removed. Listing an MLX runtime says the same thing. |

Shard `i` covers items `[i * shard_size, min((i + 1) * shard_size, dataset_items))`.

### 2.1 Pinned Is Not Audited

A runtime runs only if all three parties accept it:

1. The **requester** lists it in the manifest.
2. The **Guild** has it on its approved list. The broker refuses jobs that name any other runtime, and stops leasing shards for one that is taken off the list.
3. The **worker** has it on its own list. The broker leases only matching shards, and the worker checks again before it starts anything.

---

## 3. Quotes and Reservations

1. Every lease carries a **quote**, which is the job's `ncu_per_shard` unless the task is to score a text (point 4). Receipts no longer carry an amount.
2. The first lease of a shard **reserves** its quote and the price of an audit (point 4) against the requester's balance. The broker does not grant it if `balance - reserved - quote` would fall below the overdraft limit. The job stays open and resumes once the requester earns credit. Leases for looking at a result need no credit any more. Otherwise a worker could hold leases until the requester has none left and hand in inventions, which nobody may look at. One audit can go beyond the limit, so that whoever has not earned anything yet can still have expensive shards done.
3. A lease is a promise to pay. A shard that verifies is charged and credited at its quote even if the requester's balance has decayed in the meantime.
4. Every credit to a worker is matched by a debit from the requester. Audits and tie-breaks that repeat the work are ordinary leases, so they cost and pay the same. If a job is audited by likelihood, a score has a price of its own, which depends on the size of a shard and is never higher than the quote ([RFC-0006](0006-likelihood-audits.md) §3.2). The expected cost of a job is `shards * (ncu_per_shard + spot_check_rate * audit)`. Here, `audit` is `ncu_per_shard` for a repetition, and twice the price of a score otherwise. This is also the estimate used for escrow collateral.

The requester sets the price, within bounds chosen by the Guild. Until a benchmark suite can rate hardware (RFC-0001 §4.1), a price that is unfair for the work involved is a matter for the Guild's members, who know each other.

---

## 4. Leases

A worker polls the broker with its runtimes and available memory and receives at most one lease per request.

- **Expiry.** A lease lasts a few minutes, and the worker renews it while running, up to a hard maximum. A lease that lapses frees the shard. Receipts for lapsed leases are refused.
- **Retry limit.** A shard is marked `failed` after a fixed number of first executions, 5 by default, that lapsed, were released, turned out to be wrong, or did not count because nobody had looked at them (§5.3). A single worker, broken or malicious, must not be able to cause this:
  - At most half of these failures, rounded up, count if they come from the same worker.
  - Whoever gives up a shard twice leaves running it to others for an hour. Otherwise they could take it back before anybody else asks, again and again.
  - Whoever gives up more executions of a job than they finish, by the same number and within an hour, starts nothing else in this job until the hour is over. Two broken machines would fail every shard within minutes without this. Scoring (RFC-0006) is still open to them, but a rerun is not, because they would know that it is an audit (§5.1).
  - Among first executions, shards that failed least often go first, so a few that nobody can run do not hold up the rest.

  A job has to end even if there is only one worker to try it. If nobody else had a lease in the Guild for a day, the first and the third rule do not apply, because nobody is there to take over. If nobody else touched this job for a day, for example because it needs a runtime that they lack, the first rule does not apply. The exception is a worker with an open case, who may have to wait for the operator (§5.3).

  These rules make sabotage slow and visible, not impossible. Two workers can fail a shard together, whether they cooperate or their machines are broken. A single one can if the job waits behind others for a day. The status of a job says how often workers gave up, so that its requester can cancel a job that nobody can run.
- **Concurrency limit.** A worker holds a bounded number of leases, so one node cannot lock up a job.
- **Outputs.** A lease takes one output. If it ends without a receipt, the broker deletes that again, unless another lease has the same one. Otherwise anyone could fill the disk with shards that they never finish.
- **Ordering.** Jobs are ordered by the requester's effective balance plus an aging bonus per hour waited. Within a job, audits and tie-breaks go first.

---

## 5. Adjudication

### 5.1 Lifecycle of a Shard

```text
            sampled             disagree
 primary ------------> audit -------------> tie-break
    |                    |                      |
    | not sampled        | agree                | two of three agree
    v                    v                      v
 verified <----------- verified <----------- verified

 primary: too many failed attempts ------> failed
 tie-break: no two agree, or no taker ---> failed
```

1. The broker decides whether to audit a shard **after** it has the primary receipt, and tells nobody. A lease does not reveal whether it is an audit.
2. An auditor must be a different participant from everyone who already ran the shard, and must not be the requester. A requester who could audit their own job could dispute honest work to avoid paying for it.
3. If the audit disagrees, a third worker breaks the tie. Whoever agrees with the tie-breaker is paid. A worker who disagrees with both others is not paid and has lost the verdict (§5.3).
4. If all three disagree, nobody is paid and nobody is penalized: the job is probably not reproducible as written.
5. If nobody takes an audit within the audit window, the primary is accepted and recorded as **unaudited**, unless its worker has an open case (§5.3). If nobody takes a tie-break, the shard fails and neither side is penalized.

### 5.2 Agreement

- **Rerun** (`scheduling.audit = "rerun"`, the default): same runtime and same `output_sha256`. Audits are leased only to workers that can use the primary's runtime.
- **Likelihood** (`scheduling.audit = "likelihood"`): two workers score the primary's text instead of writing another one. Any listed runtime may audit any other, which is what lets CUDA and MLX workers check each other. The rest of §5.1 changes as well; see [RFC-0006](0006-likelihood-audits.md) §3.

### 5.3 Lost Verdicts

Whoever loses a verdict has an open **case** until an operator closes it. That happens to a worker whom both others contradict, and to the writer of a text that the model cannot have written (RFC-0006 §3). A shard opens one case per member at most, even if they wrote a text and scored it as well.

| Open cases | What follows |
| :--- | :--- |
| 0 | The job's `spot_check_rate` says how much is audited. |
| 1 or 2 | Everything that this member runs is audited. It does not count unless somebody else has looked at it: if nobody does in time, the member is not paid, and the shard starts over with somebody else. |
| 3 or more | The same, and there are no more leases. What nobody has begun to look at starts over at once, because its requesters would have to pay for the audits. |

**Only an operator closes a case.** Honest work does not. Whoever could work off a case would cheat again after that, or pay for cheating in expensive shards with cheap ones. A case is no proof that somebody cheated. With `rerun`, it can also mean another kind of hardware (RFC-0003 §5.3), and in a small Guild, two members can contradict an honest third one together. So somebody has to look. `hearthd member cases` lists what others contradicted, and how many results of this member count without an audit. `hearthd member reinstate` closes the cases.

**Results count in the order in which they were handed in.** It takes no time to invent a text, but it can take others a day to find out. While others look at a result, those that the same worker hands in later wait, in all jobs. If the worker wins, they count, up to the next one that is being audited. If not, the table applies to them. If somebody contradicts the result, but nobody can say who is right, those that waited are audited. Scores do not hold up anything, because each is compared with another one in any case.

Before, members had a reliability that rose by 0.01 with each paid shard and fell by 0.25 with each lost verdict, and below 0.40 they got no leases. Most paid shards were never looked at, so whoever cheated only now and then was not stopped. This is how both rules fare if a worker hands in 5,000 shards, 5 % of them are audited, and no operator does anything, in 2,000 simulated runs:

| The worker invents… | Before: stopped after | invented texts accepted | Now: stopped after | invented texts accepted |
| :--- | ---: | ---: | ---: | ---: |
| everything | 87 | 108 | 16 | 19 |
| everything, before anybody can look | too late | 4,749 | 16 | 19 |
| every second text | 363 | 244 | 32 | 19 |
| one in five, at random | in half of the runs | 689 | 81 | 19 |
| one in fifty, at random | never | 95 | 741 | 18 |
| only while fully trusted | never | 2,116 | never | 19 |
| only the most expensive ones, one in 20 | never | 238 | 320 | 19 |

"Stopped after" is the median, and accepted texts are averages. A worker who invents texts gets away with about 19 of them, whatever the pattern, because that is how many pass on average before the dice choose one: `1 / spot_check_rate - 1`. In 5 % of the runs, it was almost 60 or more. With the lowest rate of 1 %, it would be 99 on average.

All of this takes for granted that audits end with a verdict. They do not in these cases:

- **There are not enough others.** It takes two of them to contradict a worker, neither of whom is the requester. In a Guild of three, nobody gets a case for a job of somebody else. If nobody looks at a result before the window ends, it counts as unaudited, and so does what waited for it.
- **Nobody else has the runtime.** Only the same runtime can audit a `rerun`. A worker who is the only one to offer it can hand in anything. Jobs that others cannot repeat should use `likelihood`.
- **Somebody helps.** A text passes if its writer and one accomplice both score it as fitting (RFC-0006 §3). Whoever reads the text of a member with a case and says nothing cannot hand it in as their own later, but they can pass it on to somebody else.

What this costs honest members:

- **Payment takes longer** if others take long to look at an earlier result, for one audit window, or up to two with `rerun` and three with `likelihood` if they do not agree. The NCU stay reserved, so they are not lost, but the requester cannot use them for other shards in the meantime. Most jobs hardly close later, because they wait for their own audits as well.
- **Machines that err** get cases as well. If one is wrong once in 1,000 shards and no operator looks at its first case, it is stopped within 5,000 shards in 13 % of all runs. Before, that never happened. With the third case, it also loses the pay for everything that nobody had begun to look at, which can be a day of honest work.
- **Requesters pay for the audits** of whoever has a case, which the estimate in §3 does not include.

New members do not have to prove themselves, unlike peers in [RFC-0008](0008-work-between-guilds.md) §5.2. An operator vouches for them, and a Guild of three would have to do everything twice.

---

## 6. Artifacts and the Escrow Clock

1. A job **closes** when every shard is verified or failed. Its **artifact** is the concatenation of the verified shard outputs in shard order.
2. `publication_deadline_hours` counts from the moment the job closes.
3. The requester publishes the artifact and submits a claim with its SHA-256 and public revision. The broker refuses a claim whose digest differs from the artifact it assembled.
4. The claim must arrive before the deadline; confirming it may take longer. [RFC-0005](0005-publication-checks.md) describes how the broker checks it.
5. A requester may **cancel** a job. Shards that nobody holds are dropped, and running ones finish and are paid. Results of a member with an open case are still audited first (§5.3). Otherwise a requester could have a friend read them, and then cancel the job instead of paying for them. If at least one shard was verified, the result must still be published.
6. If a job closes with no verified shard, there is nothing to publish and the collateral is released.

---

## 7. Authentication

Members register an Ed25519 public key with their Guild. Signatures cover a domain tag followed by length-prefixed fields, so no two messages share an encoding.

- **Requests** sign the Guild domain, the caller, method, path, timestamp, and body digest. The broker rejects timestamps more than 60 seconds off.
- **Receipts** sign the lease, job, shard, worker, runtime, output digest, metrics, and scores. The broker keeps them so a third party can check a dispute later. The domain tag contains a version. If the fields change, so does the version, and older receipts can only be checked with the rules of their time.
- **Manifests** are signed as submitted, byte for byte.

Signatures protect integrity, not confidentiality, and responses to members are not signed. Run the broker behind TLS or inside a private network.

### 7.1 Copies

Whoever can read a request can send it again while its timestamp is good. Such a copy must not have an effect of its own.

The broker therefore remembers every request that changes something, except outputs and receipts, for longer than it accepts a copy, and acts on it only once. It also remembers requests that it refused and those for which there was no work. Otherwise a copy could succeed a moment later, and the member would not know. The same goes for a request that was refused because its timestamp was too far ahead: its copy would be good when that time comes. The broker remembers up to 10,000 of these for each member, with timestamps of up to a day ahead.

What a copy gets depends on the request:

- **Lease:** the same answer as the request, with the same lease if there was one. The copy can be the first to arrive, and then the worker still has to learn of its lease.
- **Renewal:** the current end of the lease.
- **Giving back a lease:** a refusal.
- **Submission:** a refusal. The broker remembers a submission before it downloads the dataset, and goes on with it if the client hangs up. Otherwise a copy that came first and was abandoned would keep the job out. So a job can still appear after its requester gave up waiting. Whoever is not sure submits the same manifest again: the broker accepts it, or names the job that is already there.
- **Cancelling:** the state of the job.
- **Report of a publication:** the state of the job if that report still counts, and a refusal if another one has replaced it or an operator has rejected it.

All of these have to arrive in full before their timestamp is too old. Outputs and receipts can be repeated, because a lease accepts one of each. They can be large, so only their headers have to arrive in time.

Two machines of one member may ask for work in the same millisecond, and one request would then be a copy of the other. So a client adds a random `nonce` to the query of a request for a lease. The broker does not read it, but the signature covers it.

The broker does not know a request that got lost on the way, that failed because its database did not respond, or that was too early and beyond the limits above. A copy of such a request can still succeed until its timestamp is too old. Nor does any of this help against someone who can stop messages. They can keep the answer from a worker, who then holds a lease without knowing it.

---

## 8. Open Questions

1. **Pricing:** Can a benchmark suite detect an unfair `ncu_per_shard` without rating every model and prompt length?
2. **Unresolved shards:** Should the Guild compensate three honest workers whose results all differ?
3. **Machine keys:** A member's machines share one key today. Should each machine have its own, vouched for by the member?
4. **MLX runtimes:** Metal is not reachable from Linux containers. What exactly should an MLX runtime digest cover: a locked Python environment, a signed app bundle, or something else?
5. **Picking shards:** Whoever finishes one shard for each one they give up can choose those that look like less work. Is that worth a limit?
