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

An audit compares three likelihood ratios over all tokens of the text, including the decision to stop:

- `hotter`: the likelihood at `4/3 · T`, divided by the likelihood at `T`
- `colder`: the likelihood at `4/5 · T`, divided by the likelihood at `T`
- `copied`: the likelihood if parts of the text were copied from earlier completions of the shard, divided by the likelihood at `T` (§2.2)

The **score** of a completion consists of two numbers. The first is the logarithm of the mean of `hotter` and `colder`, the second is the logarithm of `copied`. For a text that the model wrote, each ratio has an expected value of at most 1, whatever the model, the prompt, the length, and the completions before it. Each of the two numbers is therefore 10 or more for at most one in 22,000 texts of the model, since `e^10 = 22,026`.

The two are not combined, because scorers have to prove that they did the work (§3). In a long honest text, `hotter` and `colder` are almost 0, and how close they are to it takes the model to find out. `copied` is exactly 1 for every text that shares nothing with earlier ones, which anybody can guess. The mean of all three would then be 1/3, whatever the model says.

Three cases need a rule of their own:

- **Greedy decoding.** At temperature 0, any deviation would have probability 0, although rounding can swap two tokens that are equally likely. Below 0.2 the runtime scores at 0.2 and only `hotter` counts. Rollouts of a prompt are then the same, or nearly so. Copies prove nothing, and the second number is 0.
- **Length.** A completion with `finish_reason: "length"` skips the decision to stop. If its text has fewer tokens than `max_tokens`, or any text has more, by over a tenth and 4 tokens, the first number is 1000 and the second 0.
- **Tokens.** The auditor gets text and splits it into tokens again. This can give other tokens than the model chose, and some of those look almost impossible. At temperatures up to 0.8, it happened in up to 10 % of the completions in English, code, or math, and in up to 43 % of those in Japanese, Hindi, or emoji. The two temperatures are close enough to `T` that it does not matter for the former. For the latter it can, and an honest worker may lose (§5, §6). `copied` limits what a single token can prove. If the token limit cut a character in half, the auditor leaves out that character and the spaces before it.

### 2.2 Copies

The temperatures say little about a short text, and nothing about whether a text is new. A shard with one stock phrase for every prompt would pass, and so would one with the same honest answer for all rollouts of a prompt.

Imagine a **copyist** who runs no model. It looks at the last three tokens and writes what followed on them in an earlier completion of the shard. If there were several continuations, it picks each as often as it occurred. If there was none, it writes what the model would. Now let the model and the copyist write a text together: either may begin, and after each token the pen changes hands with a probability of 1/32. `copied` compares how likely the text is under this arrangement with how likely it is if the model writes alone.

For each token `t`, the copyist is ahead of the model by

```text
c(t) / max(p(t), 1/1000)   if the three tokens before t occurred in an earlier completion
1                          otherwise
```

where `c(t)` is the share of those occurrences that `t` followed on. This has two useful properties:

- **Honest repetition is free.** The copyist is one more way to write texts, and on average none explains the model's own texts better than the model does. If a model answers "Yes" to almost everything, a hundred times "Yes" is as likely from the model as from the copyist.
- **A copy counts by how unlikely it is.** A phrase that the model would write once in 10,000 times is evidence from its second occurrence on, whether it is a whole completion, a beginning, or an ending.

The details are part of the rule, because every scorer has to arrive at the same number:

- Completions are compared in the order of the output. Those with 1000 as their first number are left out. The beginning of a text is a context of its own, and its end counts as a token.
- Repetition within a text does not count. A model that repeats an emoji may do so in tokens that nobody would expect from the text, and would then be blamed for each of them.
- No token counts as less likely than 1/1000, again because the text may be split into other tokens. This only ever helps the accused.
- The copyist remembers the whole shard. If it forgot anything, a worker could write the first rollouts of a prompt and repeat them as soon as they are forgotten. For the largest shard that §4.1 allows, this takes 0.5 GB of memory and 2 seconds.

### 2.3 A Shard

The **evidence** against a shard is

```text
sum over all completions of ln(1 + (e^s - 1) / 32)
```

where `s` is either the first or the second number of each score. The shard **does not fit the model** if one of these two sums exceeds `ln(2,000,000) = 14.5`.

For an honest shard, each term has an expected value of at most 1 before taking the logarithm, given the completions before it, and so has their product. By Markov's inequality, each sum of an honest shard is above the limit at most once in two million times, and one of them at most once in a million times. This is a bound and not an estimate, but it is about the tokens that the model chose. Where the auditor finds others, it can fail (§5).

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
3. Two scorings **agree** if both numbers of every score differ by at most 0.05, or by at most 1 % of the larger one.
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

`rerun` repeats the work and compares bytes. `likelihood` works between any of the listed runtimes. It needs a workload that generates text, but no verifier. `max_tokens` has to be at least 16, because the tolerance for the length of a text (§2.1) would otherwise include an empty one.

A shard may have at most 32,768 completions, so that a receipt stays small, and at most 4,194,304 tokens, if every completion is as long as `max_tokens` allows. Otherwise a primary could fill a large shard with text up to the limit, no scorer would finish within a lease, and the text would pass as unaudited. A 1.5B model on an NVIDIA GB10 scores about 800 tokens per second (RFC-0007 §5), which makes an hour and a half for the largest shard. A lease ends after two hours by default. Larger models are slower, so their jobs need smaller shards.

`scheduling.tolerance` is removed. It promised more than it could prove, and nothing computes a metric for `train.local_step` yet.

### 4.2 Lease, Output, and Receipt

- A lease has a new field, `output_to_score`. If it is set, the task is to score the output with this SHA-256.
- `GET /v1/leases/{lease_id}/output` returns that output to the holder of the lease. The worker checks the digest, and that the output has the right shape and labels, before it gives the texts to the runtime.
- A receipt has a new field, `scores`, with the two numbers for each completion, such as `[-3.41, 0.0]`. It is covered by the signature. `output_sha256` names the output that was scored. A receipt for an ordinary execution has no scores.

The published artifact does not change.

### 4.3 Runtime

The driver of RFC-0003 has a second task. Its request also carries the completions, and it answers with one line per completion:

```json
{"tokens": [[40, -0.3127], [2776, -1.9204], [151645, -0.0051]], "hotter": -0.31, "colder": 0.12}
```

`tokens` has the ID of each token and the logarithm of its probability at `T`. If the model stopped, the last one is the token that ends a text. A text that the model cannot have written gets `null`. `hearthd` turns these into scores, so the rules of §2 exist only once.

It computes them in `float32`, whatever the precision of the model. In `bfloat16`, the scores of honest workers with different hardware differ by up to 11 ([RFC-0007](0007-cuda-runtime.md) §4).

---

## 5. Measurements

Unless a row says otherwise, the job names `Qwen2.5-0.5B-Instruct-4bit` and asks for four completions for each of 33 GSM-Hard questions, with up to 512 tokens, at temperature 0.8. The columns with percentages say how often a shard of 132 honest completions is refuted after some of them were replaced at random places, in 1,000 trials. The limit for the evidence is 14.5.

**Text that needed a model.**

| Who wrote it | Median of the first number | 10 % replaced | 25 % replaced |
| :--- | ---: | ---: | ---: |
| The model | -4 | 0 % | 0 % |
| Another family (`Llama-3.2-1B`) | 13 | 100 % | 100 % |
| A sibling (`Qwen2.5-Coder-0.5B`) | 8 | 99.8 % | 100 % |
| A larger sibling (`Qwen2.5-1.5B`) | 1 | 38 % | 98 % |
| The model at temperature 1.0 | 12 | 100 % | 100 % |
| The model at temperature 0.6 | 3 | 23 % | 99.9 % |
| The model, for another question | 9 | 100 % | 100 % |
| The model, with another last sentence | 0 | 6 % | 70 % |
| The same weights without quantization | -2 | 0.1 % | 3 % |

**Text that needed no model, or only once.** The columns in the middle show the evidence against a shard that contains nothing else.

| What was handed in | Temperatures | Copies | 10 % replaced | 25 % replaced |
| :--- | ---: | ---: | ---: | ---: |
| "I'm sorry, but I can't assist with that." | 3 | 1,232 | 100 % | 100 % |
| 132 variants of that sentence | 373 | 2,492 | 100 % | 100 % |
| The question | 47 | 1,239 | 27 % | 100 % |
| `#### <answer>` | 788 | 4,118 | 100 % | 100 % |
| The reference solution of the dataset | 720 | 4,362 | 100 % | 100 % |
| One honest completion for all four rollouts | -4 | 4,143 | 100 % | 100 % |
| The digit 1, 512 times | -3 | 3,458 | 100 % | 100 % |
| Three digits again and again, others in each completion | 7 | 395 | 4 % | 42 % |
| The first 80 honest tokens, then their last sentence again and again | 35 | 872 | 33 % | 90 % |
| One word again and again, another in each completion | 17 | -2 | 0 % | 0 % |

Some answers are short or much alike by nature. These rows are for other prompts:

| What was handed in | Temperatures | Copies | Refuted after |
| :--- | ---: | ---: | ---: |
| "I'm sorry…" for a Japanese poem | -2 | 547 | 5 completions |
| "No" to questions with yes or no | 3 | 293 | 9 |
| "Yes" to questions with yes or no | 0 | 36 | 51 |
| Honest poems in Japanese, each for another prompt | -3 | 88 | 65 |
| Honest code, each for another prompt | 7 | 11 | never |
| Honest refusals, each for another prompt | 0 | 3 | never |

**Honest text.** 40 shards from three models (`Qwen2.5-0.5B-Instruct-4bit`, `Llama-3.2-1B`, `Qwen3-0.6B`) at temperatures from 0.3 to 1.5: solutions, numbers, single words, yes or no, code, refusals, Japanese poems, Hindi, Thai, Amharic, and emoji. The evidence for copies was at most 1.1. That of the temperatures was at most 0.2 for English, code, and math.

It was higher for text with rare characters, because the auditor splits that into other tokens than the model chose. At temperature 0.8 and above, single emoji reached 8. At 0.3, three honest shards were **refuted**: single emoji with 142, translations into Hindi, Thai, and Amharic with 105, and Japanese poems by `Llama-3.2-1B` with 39. With the tokens that the model had chosen, all three were below 4. The evidence also grows with the shard: of shards with 1,056 single emoji, drawn again from the 132 that `Llama-3.2-1B` wrote, almost all were refuted at temperature 0.8 and 1.3 as well. Of those with 132, it was a quarter at 0.8 and 1 in 200 at 1.3. A single odd completion can be enough: without the oddest one, none of the shards at 0.8 would have been refuted.

**Two honest scorers.** An Apple M4 with MLX and an NVIDIA GB10 with CUDA scored the same 588 texts of up to 3,000 tokens. The first numbers of their scores differ by at most 0.002. Scoring a text with other weights moves most scores by more than 1, usually by 15 to 30. RFC-0007 §5 has the details.

---

## 6. What This Does Not Prove

- **That a text is new.** Copies are only noticed within a shard. A worker can hand in a text from another shard, from an earlier job, or from a dataset that somebody published. Every copy is as likely as the original. A rerun with exact comparison catches this, a likelihood audit does not (§7, question 1).
- **That a shard of a few short texts is honest.** The first use of a stock phrase has nothing to be compared with, and it takes a few more to reach the limit (§5). A job that wants such phrases to be found needs more completions per shard.
- **That an answer belongs to its prompt, if the honest answers are much alike.** Real refusals or short programs of the model, collected once and handed in for other prompts, pass. Such tasks need `rerun`.
- **That a text makes sense.** A model that sees a word twenty times expects it again, so a loop is likely once it has begun, and small models do write loops. If every completion repeats another word, the shard can pass, even if it contains nothing else, and the worker is paid. The shard in §5 was refuted, but would not have been with one other word in place of the unlikeliest. A verifier labels such answers as wrong, which lowers the pass rate but is no reason to refuse payment.
- **That a refuted worker cheated, if the text has rare characters.** Honest text in scripts or emoji that a tokenizer can split in several ways may be refuted, above all at low temperatures, and the more likely the larger the shard is (§5). Until outputs contain the tokens (§7, question 3), jobs that ask for such text should use `rerun`.
- **Small differences.** Weights with 8 instead of 4 bits write text that the 4-bit model finds normal. A worker who replaces one word is not caught either. The more a model differs, the fewer texts are needed to notice.
- **That two workers do not cooperate.** A primary and one scorer who agree on made-up scores can pass any text off as audited, if they get both leases. A rerun has the same limit.
- **That a scorer did the work, if the text is trivial.** A model that is certain of every token gives any such text a score near 0, and so does a guess. This matters for tasks with one obvious answer of a few tokens. Those need `rerun`.
- **That nobody chose among honest texts.** Writing eight completions and handing in the best four costs more work instead of less, but it raises the pass rate.

If the same hardware is available, `rerun` remains the better choice.

---

## 7. Open Questions

1. **Copies:** The scorer knows how unlikely it is that two rollouts share a long passage. A second number per completion could report that. How long may honest rollouts agree, and what does a copy from an earlier job look like? *Answered by §2.2 for copies within a shard: a third ratio does it, without a limit for the length. Copies from elsewhere remain open. The broker has seen all shards of a job and could look for long passages that two of them share, but it does not know how likely those are.*
2. **CUDA:** Do `vllm` and MLX agree within the limits of §3? The runner for CUDA should bring this measurement along. *Answered by [RFC-0007](0007-cuda-runtime.md): yes, in `float32`, and within much tighter ones.*
3. **Tokens in the output:** Publishing the token IDs would remove the uncertainty about how text is split, and training on rollouts wants them anyway. Is that worth an artifact three times the size? It would also keep honest workers from being refuted for text with rare characters (§5), which nothing else fully prevents.
4. **Price:** Should the Guild set the price of a score, once it knows what scoring costs on its hardware? Half a shard is too little if scoring takes as long as writing.
5. **Stock phrases:** How does an audit notice one phrase that is plausible enough for any prompt (§6)? A model that samples rarely repeats itself, so many equal completions could count against a shard, in proportion to how unlikely each of them is. *Answered by §2.2.*
