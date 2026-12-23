# RFC-0006: Audits by Likelihood

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0001](0001-protocol.md) §6.2, [RFC-0002](0002-single-guild-broker.md) §2, §3, §5, [RFC-0003](0003-runners.md) §2. Replaces [RFC-0004](0004-verifiers.md) §5 and answers its open question 1.
- **Amended by:** [RFC-0007](0007-cuda-runtime.md) (scores in `float32`, a tighter limit for their agreement, CUDA)
- **Scope:** How a worker with other hardware finds out whether the model named in a job wrote a text

---

## 1. Problem Statement

An audit used to repeat the work of the primary and compare the bytes. This is the strongest audit there is, but it needs the same runtime on the same hardware. For everyone else there was `scheduling.tolerance`, which compared pass rates. That could be cheated: whoever knows the pass rate of the model can invent texts with the same rate, without running anything.

A language model can do more than write a text. It can also say how likely it is to write a given one. That number is almost the same on any hardware, and nobody can guess it without running the model.

---

## 2. Scoring a Text

### 2.1 One Completion

A model that samples at temperature `T` picks token `t` with probability `p(t)`. If a text was sampled that way, its likelihood at `T` should beat its likelihood at any other temperature. If another model or a script wrote it, some tokens are less likely than they should be, and a **higher** temperature explains the text better. If somebody picked the most likely tokens instead of sampling, a **lower** temperature does.

The runtime computes two likelihood ratios over all tokens of the text, including the decision to stop:

- `hotter`: the likelihood at `4/3 · T`, divided by the likelihood at `T`
- `colder`: the likelihood at `4/5 · T`, divided by the likelihood at `T`

The **score** of a completion is the logarithm of their mean. For a text that the model wrote, the mean ratio has an expected value of exactly 1, whatever the model, the prompt, and the length. The model therefore writes a text with a score of 10 or more at most once in 22,000 times, since `e^10 = 22,026`.

Three cases need a rule of their own:

- **Greedy decoding.** At temperature 0, any deviation would have probability 0, although rounding can swap two tokens that are equally likely. Below 0.2 the runtime scores at 0.2 and only `hotter` counts.
- **Length.** A completion with `finish_reason: "length"` skips the decision to stop. If its text has fewer tokens than `max_tokens`, or any text has more, by over a tenth and 4 tokens, the score is 1000.
- **Tokens.** The auditor gets text and splits it into tokens again. In 3 to 8 % of the completions this gives other tokens than the model chose. The two temperatures are close enough to `T` that it hardly matters (§5). If the token limit cut a character in half, the auditor leaves out that character and the spaces before it.

### 2.2 A Shard

A shard with the scores `s` **does not fit the model** if

```text
sum over all completions of ln(1 + (e^s - 1) / 32)  >  ln(1,000,000) = 13.8
```

For an honest shard, each term has an expected value of 1 before taking the logarithm, and so has their product. By Markov's inequality, an honest shard is above the limit at most once in a million times. This is a bound and not an estimate.

The factor 1/32 decides what the rule is good at. An ordinary completion lowers the sum by at most 0.03, so a few invented ones are not outweighed by many honest ones.

---

## 3. Who Scores

An auditor who only says "looks fine" cannot be told from one who did the work. Two independent scores can: every number has to match, and nobody can guess them.

```text
            sampled            1st, 2nd score differ
 primary ------------> audit -------------------------> tie-break
    ^  |                 |                                  |
    |  | not sampled     | scores agree                     | 3rd agrees with one
    |  v                 v                                  |
    | verified <---- text fits <----------------------------+
    |                    |
    +--------------------+ text does not fit: somebody else starts over
```

1. The broker samples a shard after it has the primary receipt, as before.
2. **Two** workers score the text, one after the other. Neither may be the requester. The second may be the primary: its text is fixed by then, and lying about the score only leads to a tie-break by a stranger. The first may not, because until somebody else has scored, the primary would gain from letting the window pass. For the same reason, whoever returns a lease for scoring, or lets it lapse, is not asked to score this text again.
3. Two scorings **agree** if every pair of scores differs by at most 0.05, or by at most 1 % of the larger one.
4. If they do not agree, a third worker scores the text, who is not the primary either. Whoever agrees with the third is right. If nobody does, the shard fails, and nobody is paid or penalized.
5. If the agreed scores fit the model, the shard is verified and everyone who was right is paid. If they do not, the primary is not paid and loses reliability, the scorers are paid, and the shard starts over. Workers who lost on a shard get no second try at it. Starting over counts as a failed attempt.
6. Every score has an audit window of its own. If the second window ends without a score, that score alone cannot blame anyone. If it fits, the shard is accepted as **unaudited** and both are paid. If it does not fit, the shard fails.

A lease for scoring says so, unlike a repeated execution. This does no harm, because a lazy auditor is caught by the second score. It does not say whether it is the first, second, or third.

**Texts that nobody can score.** If every scorer had to give up, the text would pass as unaudited. The broker therefore refuses an output that does not have one completion per rollout, even if the job has no verifier. The runtime rules out a text that is too long before it spends time on it, a text with a token that the model does not have, and one that claims to have ended if the model has no token for that.

**Price.** A score pays half of `ncu_per_shard`, so an audited shard costs as much as before, and the estimate in RFC-0002 §3 stays valid. For small models and shards of about a hundred completions, however, scoring took about as long as writing, on an Apple M4 as well as on an NVIDIA GB10 (§7, question 4).

---

## 4. Protocol

### 4.1 Manifest

```toml
[scheduling]
audit = "likelihood"   # default: "rerun"
```

`rerun` repeats the work and compares bytes. `likelihood` works between any of the listed runtimes. It needs a workload that generates text, but no verifier, and at most 32,768 completions per shard. `max_tokens` has to be at least 16, because the tolerance for the length of a text (§2.1) would otherwise include an empty one.

`scheduling.tolerance` is removed. It promised more than it could prove, and nothing computes a metric for `train.local_step` yet.

### 4.2 Lease, Output, and Receipt

- A lease has a new field, `output_to_score`. If it is set, the task is to score the output with this SHA-256.
- `GET /v1/leases/{lease_id}/output` returns that output to the holder of the lease. The worker checks the digest, and that the output has the right shape and labels, before it gives the texts to the runtime.
- A receipt has a new field, `scores`, with one number per completion. It is covered by the signature. `output_sha256` names the output that was scored. A receipt for an ordinary execution has no scores.

The published artifact does not change.

### 4.3 Runtime

The driver of RFC-0003 has a second task. Its request also carries the completions, and it answers with one line per completion:

```json
{"tokens": 412, "hotter": -9.31, "colder": -4.76}
```

`hearthd` turns these into scores, so the rules of §2 exist only once.

It computes them in `float32`, whatever the precision of the model. In `bfloat16`, the scores of honest workers with different hardware differ by up to 11 ([RFC-0007](0007-cuda-runtime.md) §4).

---

## 5. Measurements

The text was written for GSM-Hard questions with up to 512 tokens at temperature 0.8. The job names `Qwen2.5-0.5B-Instruct-4bit`. The last two columns say how often a shard of 132 completions is caught if only some of them were replaced.

| Who wrote it | Median score | 10 % replaced | 25 % replaced |
| :--- | ---: | ---: | ---: |
| The model | -4 | 0 of 20,000 honest shards | |
| Another family (`Llama-3.2-1B`) | 25 | 100 % | 100 % |
| A sibling (`Qwen2.5-Coder-0.5B`) | 13 | 100 % | 100 % |
| A larger sibling (`Qwen2.5-1.5B`) | 5 | 99.8 % | 100 % |
| The model at temperature 1.0 | 10 | 100 % | 100 % |
| The model at temperature 0.6 | 3 | 40 % | 99 % |
| `#### <answer>` and nothing else | 8 | 100 % | 100 % |
| The reference solution of the dataset | 24 | 100 % | 100 % |
| The model, for another question | 10 | 100 % | 100 % |
| The first 80 tokens, then a loop | 1 | 50 % | 99 % |
| The model, with another last sentence | 2 | 65 % | 99.9 % |
| The same weights in 8 bits | -1 | 0 % | 0 % |

Honest shards stayed at or below -1.0, far from the limit of 13.8. The same holds with `Llama-3.2-1B` and `Qwen2.5-1.5B` as the named model, at the temperatures 0, 0.6, and 1.0, and for text of an unquantized model.

**Two honest scorers.** An Apple M4 with MLX and an NVIDIA GB10 with CUDA scored the same 588 texts of up to 3,000 tokens. Their scores differ by at most 0.002. Scoring a text with other weights moves most scores by more than 1, usually by 15 to 30. RFC-0007 §5 has the details.

---

## 6. What This Does Not Prove

- **That a text is new.** A worker can hand in one honest completion for all rollouts of a question, or one that somebody published before. Every copy is as likely as the original. A rerun with exact comparison catches this, a likelihood audit does not (§7, question 1).
- **That a short text belongs to its prompt.** The score only compares temperatures, and a few tokens say little about those. A shard in which all 132 completions are "I'm sorry, but I can't assist with that." fits `Qwen2.5-0.5B-Instruct-4bit` at temperatures 0.8 and 1.0. Whoever knows such a phrase is paid without running the model, until somebody reads the texts (§7, question 5).
- **Small differences.** Weights with 8 instead of 4 bits write text that the 4-bit model finds normal. A worker who replaces one word is not caught either. The more a model differs, the fewer texts are needed to notice.
- **That two workers do not cooperate.** A primary and one scorer who agree on made-up scores can pass any text off as audited, if they get both leases. A rerun has the same limit.
- **That a scorer did the work, if the text is trivial.** A model that is certain of every token gives any such text a score near 0, and so does a guess. This matters for tasks with one obvious answer of a few tokens. Those need `rerun`.
- **That nobody chose among honest texts.** Writing eight completions and handing in the best four costs more work instead of less, but it raises the pass rate.

If the same hardware is available, `rerun` remains the better choice.

---

## 7. Open Questions

1. **Copies:** The scorer knows how unlikely it is that two rollouts share a long passage. A second number per completion could report that. How long may honest rollouts agree, and what does a copy from an earlier job look like?
2. **CUDA:** Do `vllm` and MLX agree within the limits of §3? The runner for CUDA should bring this measurement along. *Answered by [RFC-0007](0007-cuda-runtime.md): yes, in `float32`, and within much tighter ones.*
3. **Tokens in the output:** Publishing the token IDs would remove the uncertainty about how text is split, and training on rollouts wants them anyway. Is that worth an artifact three times the size?
4. **Price:** Should the Guild set the price of a score, once it knows what scoring costs on its hardware? Half a shard is too little if scoring takes as long as writing.
5. **Stock phrases:** How does an audit notice one phrase that is plausible enough for any prompt (§6)? A model that samples rarely repeats itself, so many equal completions could count against a shard, in proportion to how unlikely each of them is.
