# RFC-0006: Audits by Likelihood

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0001](0001-protocol.md) §6.2, [RFC-0002](0002-single-guild-broker.md) §2, §3, §5, [RFC-0003](0003-runners.md) §2, §4, §5.3, [RFC-0004](0004-verifiers.md) §3. Replaces RFC-0004 §5 and answers its open question 1.
- **Amended by:** [RFC-0007](0007-cuda-runtime.md) (scores in `float32`, a tighter limit for their agreement, CUDA), [RFC-0008](0008-work-between-guilds.md) (who may score if a peer is involved)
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
- `foreign`: the likelihood if somebody wrote parts of the text without the random numbers of the shard, divided by the likelihood if these numbers chose it all (§2.2)

The **score** of a completion consists of two numbers. The first is the logarithm of the mean of `hotter` and `colder`, the second is the logarithm of `foreign`. For a text that the model wrote as the job asks, each ratio has an expected value of at most 1, whatever the model, the prompt, and the length. Each of the two numbers is therefore 10 or more for at most one in 22,000 texts of the model, since `e^10 = 22,026`.

The two are not combined, because scorers have to prove that they did the work (§3). In a long honest text, `hotter` and `colder` are almost 0, and how close they are to it takes the model to find out. A sum would hide that behind the other number.

A few cases need a rule of their own:

- **Greedy decoding.** At temperature 0, any deviation would have probability 0, although rounding can swap two tokens that are equally likely. Below 0.2 the runtime scores at 0.2 and only `hotter` counts. Hardly anything is left to chance there, so random numbers prove nothing, and the second number is 0.
- **Tokens.** One text can be written with different tokens, and a model does not always choose those that its tokenizer would. Read with the wrong ones, honest text can look almost impossible (§5). A line of the output therefore has the `tokens` of its text, unless they are just those that the tokenizer makes of it. Whoever reads an output without tokens uses the tokenizer.
- **The end.** A completion with `finish_reason: "length"` skips the decision to stop.
- **Impossible texts.** If the model cannot have written a completion, its first number is 1000 and the second 0. This is so if its tokens do not give its text, if they are too many or too few, if the model does not have one of them, and if one of them would have ended the text earlier. The limit ends a text after exactly `max_tokens` tokens, and a model that stops has written fewer.

### 2.2 The Random Numbers of a Shard

The temperatures say little about a short text, and nothing about whether it is new. A stock phrase would pass, and so would an honest text from another prompt, from an earlier job, or from a dataset that somebody published. All of them are as likely as a text can be.

What an honest worker cannot choose is its luck. RFC-0003 §4 computes a random number for every token from the job, the shard, and the place of the completion in it. To choose a token, the runtime adds up the probabilities of all tokens in the order of the vocabulary, and takes the first one with which the sum reaches the number. The job therefore determines the text, apart from rounding.

A scorer computes the same numbers and the same probabilities. For each token, it knows whether the number chose it:

```text
 0                 below                    1 - above               1
 |-------------------|--------- p(t) -----------|-------------------|
   tokens before t                ^               tokens after t
                                  number
```

If somebody wrote the text without these numbers, they have nothing to do with it. The number then falls into the range of the token only as often as the model would have chosen it, so a passage of tokens that were not certain speaks against the text. It does not matter where it comes from. This idea is known as Token-DiFR ([Karvonen et al., 2025](https://arxiv.org/abs/2511.20621)). What follows is about two things: honest workers who round differently must not lose, and two scorers have to arrive at almost the same number.

**Rounding.** The writer's probabilities are not exactly those of the scorer. A number close to the end of a range may have chosen the token next to it. If the range decided alone, one honest token on the wrong side would have probability 0. Two scorers could also disagree about a number right at the end, although their probabilities are equal up to the sixth digit. The number is therefore taken as uncertain. Its log-odds follow a logistic distribution around the exact value with a scale of `0.1 / T`, which is what an error of 0.1 in a logit does. Then

```text
near(t)   = the probability that the uncertain number is in the range of t
choose(t) = (1 - e) * near(t) / p(t) + e
```

says how much likelier `t` is for somebody who follows the numbers than for somebody who only knows the model. The term `e` is for tokens that no rounding explains. It limits what one token can prove to a factor of `1/e`.

`foreign` is the mean of two ratios. Each compares a way to cheat with an honest text, so the mean has an expected value of at most 1 as well.

**Parts of a text.** A copy may begin or end anywhere. Imagine that the worker and somebody without the numbers write the text together: each of them may begin, and after each token the pen changes hands with a probability of 1/32. The first ratio compares how likely the text is under this arrangement with how likely it is if the worker writes alone. It is the product of `1 - q + q / choose(t)` over all tokens, where `q` is the probability that the other one holds the pen, given the tokens so far, and `e` is 1/32.

**A single token.** A worker could write honestly for a while and then claim that the model stopped, or choose one word that leads to a short answer. Everything else fits, so a single token has to be enough. The second ratio takes for granted that at most one token of the text was chosen without its number:

```text
1/2 / choose(last)  +  1/2 * (1 + sum over all n of (1 / choose(n) - 1) / (n * (1 + ln max_tokens)))
```

Half of the weight is on the last token, which decides how much work a text was. The other half is on all of them, and more on the early ones, because a text of 32,768 tokens has more places for a coincidence. Here, `e` is `1e-6`. A token that is entirely out of place can then prove a lot, but a shard still passes if this happens in one honest text.

This has four useful properties:

- **Honest repetition is free.** If the model answers "Yes" to almost everything, the numbers choose "Yes" almost always, and an honest "Yes" costs nothing. It does not matter what else is in the shard.
- **A copy counts by how much it left to chance.** Every token that could have been another one is evidence. At temperature 0.8, one copied solution, poem, or program is usually enough to refute a shard. One-word answers need more (§5).
- **There are few texts to hand in, not many.** A worker cannot write eight completions and pick the best four, because the numbers belong to a place in the shard. Nor can it try other ways to cut a copy into tokens, since each of them would have to be the choice of its number. What remains are places where a number almost chose another token (§6).
- **It takes the model to follow the numbers.** Another model, or the same one with other weights, has other ranges. The more they differ, the more often a number chooses another token.

The details are part of the rule, because every scorer has to arrive at the same number:

- A number is a multiple of `2^-24` that is above 0 and at most 1, so that `float32` holds it exactly.
- A model can have several tokens that end a text. The output does not tell which one it was, so all of them count as the first one in the driver's list, for the writer as well as for the scorer.
- The scorer reports three sums for each token: the probabilities before it, its own, and those after it. Nobody subtracts one end of a range from the other. In `float32`, nothing is left of the range of an unlikely token then, or something else on each machine.
- The logarithm of `foreign` counts the tokens from 1, and a completion that ended by itself has one more, for the end.
- With the odds `u / (1 - u)` of the number, and `s = T / 0.1`, `near(t)` is the product of three terms, in which nothing is lost either. The first says how likely the uncertain number is above the lower end, `1 / (1 + (before / (p + after) / odds)^s)`. The second says the same about the upper end, `1 / (1 + (after / (before + p) * odds)^s)`. The third is `1 - ((1 + p / before) * (1 + p / after))^-s`.
- None of the three sums counts as less than `1e-30`.

### 2.3 A Shard

The **evidence** against a shard is

```text
sum over all completions of ln(1 + (e^s - 1) / 32)
```

where `s` is either the first or the second number of each score. The shard **does not fit the model** if one of these two sums exceeds `ln(2,000,000) = 14.5`.

For an honest shard, each term has an expected value of at most 1 before taking the logarithm, and so has their product. By Markov's inequality, each sum of an honest shard is above the limit at most once in two million times, and one of them at most once in a million times. This is a bound and not an estimate. It takes for granted that the writer sampled with the probabilities that the scorer computes, which is true except for rounding. The second number allows for some. A number may choose another token as long as the limit between the two, as log-odds times the temperature, is off by at most this much, and the expected value stays below 1 even if every error is in the worst direction:

| Temperature | 0.2 | 0.3 | 0.5 | 0.8 | 1.0 | 1.5 | 2.0 |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Largest error | 0.09 | 0.17 | 0.23 | 0.28 | 0.30 | 0.34 | 0.37 |

RFC-0007 §4 says how the runtimes stay below that. Of 1.6 million honest tokens, one was off by more, and ten had a number that is too close to 1 for `float32` (§5). The bound does not cover those. One such token adds about 9 to the evidence at most, so it takes two of them in a shard, at places with a lot of weight, to refute honest work.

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

1. The broker decides whether to audit a shard after it has the primary receipt, as before. If so, it also draws the completions that will be scored (§3.1).
2. **Two** workers score these completions, one after the other. Neither may be the requester. The second may be the primary: its text is fixed by then, and lying about the score only leads to a tie-break by a stranger. The first may not, because until somebody else has scored, the primary would gain from letting the window pass. For the same reason, whoever returns a lease for scoring, or lets it lapse, is not asked to score this text again.
3. Two scorings **agree** if both numbers of every score differ by at most 0.05, or by at most 1 % of the larger one.
4. If they do not agree, a third worker scores the text, who is not the primary either. Whoever agrees with the third is right. If nobody does, the shard fails, and nobody is paid or penalized.
5. If the agreed scores fit the model, the shard is verified and everyone who was right is paid. If they do not, the primary is not paid and has lost the verdict (RFC-0002 §5.3), the scorers are paid, and the shard starts over. Workers who lost on a shard get no second try at it. Starting over counts as a failed attempt.
6. Every score has an audit window of its own. If the first one ends without a score, the text is accepted as **unaudited**, unless its writer has an open case (RFC-0002 §5.3). If the second window ends without a score, the first score alone cannot blame anyone. If it fits, the shard is accepted as **unaudited** and both are paid. If it does not fit, the shard fails. If the only scorer has an open case, the score does not count and is not paid.
7. If a text does not count because nobody scored it in time, the shard starts over as well. Whoever was asked to score that text does not write the next one, because they could hand it in as their own. If they handed in a score that did not count, they may score the next one, once they have no open case.

A lease for scoring says so, unlike a repeated execution. This does no harm, because a lazy auditor is caught by the second score. It does not say whether it is the first, second, or third.

**A second try.** If a shard starts over, the next primary gets the same random numbers, and its text will be almost the same. That is intended: new numbers would give a worker who fails on purpose another draw. It also means that attempts are not independent. If the numbers of a shard are bad luck for one honest worker, they are for the next one with the same hardware. A worker who scored the first text may write the second one, and knows which completions of the first were fine. It can hand those in again, but only because they are what an honest worker would have written.

**Texts that nobody can score.** If every scorer had to give up, the text would pass as unaudited. The broker therefore refuses an output that does not have one completion per rollout, even if the job has no verifier. The runtime rules out texts that are too long, or whose tokens are wrong (§2.1), before it spends time on them. It does the same with a text that claims to have ended if the model has no token for that.

### 3.1 A Sample of the Shard

For most models, scoring a completion takes about three times as long as writing it (RFC-0007 §5). A writer works on more than a hundred texts at once, and in half the precision. To score all of a shard twice would cost six times as much as the shard itself, so an audit only looks at a part of a large one. The broker draws one completion after the other at random, until

- it has **128 completions**, or all of them,
- or those it has could contain **2^20 tokens** together.

It has no tokenizer, so it counts the `tokens` of a completion if the output names them, and otherwise the bytes of its text, but never more than `max_tokens`. No text has more tokens than bytes. English has about four bytes for each, so an audit scores 128 completions if they are shorter than about 2,000 tokens on average, and at least 32 if they are as long as a manifest allows.

- **The sample is drawn after the text is fixed.** The lease of a scorer names it. While a primary writes, nobody can know it, the broker included.
- **All completions are equally likely to be in it.** Whether the broker goes on depends on those it has, and not on the next one. A rule that left out what does not fit would let the longest texts escape, and those are the most work.
- **All scorers of a text get the same sample,** or their scores could not be compared.
- **A shard that starts over gets another one.** The next primary may have scored the first text.

Almost all shards in §5 have 132 completions, so its tables also describe the audit of a larger one. The limit for the tokens is there because a text that nobody can score in time would pass as unaudited (§4.1).

The rest of §2.3 does not change. Its bound holds for texts that are drawn one after the other, if only those before decide whether to go on. An honest shard is therefore no more likely to lose.

What a sample gives up is the certainty to see a few cheap texts among many honest ones. Some of them refute a shard alone, such as an invented solution. Of others it takes two, such as a text that ends early (§5). This is how likely a sample of a large shard is to have that many:

| Cheap completions in the shard | 1 % | 2 % | 5 % | 10 % |
| :--- | ---: | ---: | ---: | ---: |
| At least one of 128 | 72 % | 92 % | 99.9 % | 99.9999 % |
| At least two of 128 | 37 % | 73 % | 99 % | 99.998 % |
| At least one of 32 | 28 % | 48 % | 81 % | 97 % |
| At least two of 32 | 4 % | 13 % | 48 % | 84 % |

A worker would choose the longest texts for this, so 2 % of the completions can be much more than 2 % of the work. A shard with fewer completions leaves less room for that, and so does a higher `spot_check_rate`.

### 3.2 The Price of a Score

```text
price of a score = ncu_per_shard * min(1, 3 * completions to score / completions in the shard)
```

A score of 128 completions pays as much as writing 384 of them would. Nobody has to set this price. The Guild does not know how large the shards of a job are, and a requester may not know what scoring costs. The last shard of a job may be smaller than the others, but a completion in it costs the same.

A score never pays more than writing the shard, so an audit never costs more than two repetitions. In return, scorers of a shard with fewer than 384 completions earn less per hour than its writer, although less so than it seems, because the writer needs longer to start (RFC-0007 §5). It is better to ask for larger shards: they cost less to audit, and everybody spends less time on loading the model. If all shards have 1,024 completions, an audit costs three quarters of a shard.

The expected cost of a job is therefore at most `shards * (ncu_per_shard + spot_check_rate * 2 * price of a score)`, with the price for 128 completions, or for all if there are fewer. It replaces the formula in RFC-0002 §3.

Two things are not part of the price. One is the time to load the model, which matters if a shard has thousands of very short texts. The other is the prompts. A writer can reuse what it computed for a prompt, but a scorer reads it again for each completion. If prompts are much longer than the answers, scorers are underpaid (§7, question 6).

---

## 4. Protocol

### 4.1 Manifest

```toml
[scheduling]
audit = "likelihood"   # default: "rerun"
```

`rerun` repeats the work and compares bytes. `likelihood` works between any of the listed runtimes. It needs a workload that generates text, but no verifier.

A shard can be as large as with `rerun`, because an audit only looks at a sample of it (§3.1). What matters is whether a scorer can finish the sample within a lease, which ends after two hours by default. Otherwise a primary could fill a shard with text up to the limit, and it would pass as unaudited. A 14B model on an NVIDIA GB10 takes 80 minutes for 2^20 tokens. Two kinds of jobs need more than that, and nothing refuses them:

- **Larger models.** For 32B, it would be about three hours. With a `max_tokens` of 4,096 or less, a sample has at most half as many tokens.
- **Long prompts.** The broker does not know their length, so they come on top. With 128 completions, 4,000 tokens in each prompt are half a million more to read.

For such a job, the Guild has to allow longer leases.

`scheduling.tolerance` is removed. It promised more than it could prove, and nothing computes a metric for `train.local_step` yet.

### 4.2 Lease, Output, and Receipt

- A lease has a new field, `output_to_score`. If it is set, the task is to score the output with this SHA-256.
- `completions_to_score` names the completions to look at (§3.1), such as `[3, 17, 90]`. They are counted from 0 within the shard and in ascending order.
- `GET /v1/leases/{lease_id}/output` returns the whole output to the holder of the lease. The worker checks the digest, and that the output has the right shape and labels, before it gives the texts to the runtime.
- A receipt has a new field, `scores`, with the two numbers for each of these completions, such as `[-3.41, 0.0]`. It is covered by the signature. `output_sha256` names the output that was scored. A receipt for an ordinary execution has no scores.

An output line may have a new field, `tokens`, between `text` and `finish_reason` (§2.1). Every runtime writes it, whether or not the job uses likelihood audits, so an artifact always tells which tokens the model chose. That is what training on rollouts needs. The broker repeats the rest of the check in RFC-0004 §3, but it has no tokenizer and cannot tell whether the tokens belong to the text. Only audits can.

### 4.3 Runtime

The driver of RFC-0003 has a second task. Its request also carries the `completions` to score and their `places` in the shard, which determine the prompt and the random numbers of each. It answers with one line per completion:

```json
{"chosen":[[0.6482435,0.21,0.48,0.31],[0.8665042,0,0.9996,0.0004]],"hotter":-0.31,"colder":0.12}
```

`chosen` has one entry for each token, and one for the end if the model stopped: the random number, the probability of all tokens before the chosen one, its own, and that of all tokens after it (§2.2). `hotter` and `colder` are logarithms. A text that the model cannot have written gets `null`. The driver is the same for every runtime, and `hearthd` turns its answers into scores, so the rules of §2 exist only once.

It computes them in `float32`, whatever the precision of the model. In `bfloat16`, the scores of honest workers with different hardware differ by up to 11 ([RFC-0007](0007-cuda-runtime.md) §4).

---

## 5. Measurements

Unless a row says otherwise, the job names `Qwen2.5-0.5B-Instruct` and asks for four completions for each of 33 prompts, with up to 256 tokens, at temperature 0.8. vLLM wrote the texts on an NVIDIA GB10, which also scored them. The limit for the evidence is 14.5. `scripts/measure.py` writes such shards, honest and dishonest ones, and audits them. The numbers depend on the model, and a little on the machine.

**Honest text.** vLLM wrote 94 shards with 11,808 completions, using `Qwen2.5-0.5B`, `Qwen2.5-1.5B`, `Llama-3.2-1B`, and `Qwen3-0.6B` at temperatures from 0.3 to 1.3. In six of them, a completion could have 3,000 tokens. MLX wrote another eight. The evidence was at most 1.0 from the temperatures, and below 0 from the numbers. No completion had a second number above 0.2.

**Honest text for another job.** The 94 shards were also scored as if somebody had handed them in for a second job, whose numbers are others. The temperatures cannot tell the difference, but the numbers refute all 94. The table shows the evidence from them, and after how many completions it exceeded the limit:

| Task | Tokens, median | 0.3 | 0.8 | 1.0 | 1.3 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| Solutions of GSM-Hard | 256 | 1,046 / 4 | 6,992 / 1 | 12,147 / 1 | 55,436 / 1 |
| Code | 256 | 2,604 / 2 | 15,536 / 1 | 26,440 / 1 | 71,152 / 1 |
| Songs that repeat one line | 256 | 1,425 / 3 | 20,828 / 1 | 33,551 / 1 | 80,031 / 1 |
| Poems in Japanese | 137 | 3,321 / 1 | 22,706 / 1 | 43,209 / 1 | 78,691 / 1 |
| Translations | 74 | 1,446 / 2 | 7,744 / 1 | 15,774 / 1 | 61,944 / 1 |
| Refusals | 47 | 51 / 19 | 7,923 / 3 | 18,436 / 1 | 73,575 / 1 |
| Emoji | 17 | 500 / 5 | 4,392 / 2 | 9,466 / 1 | 58,211 / 1 |
| Only the result, for GSM-Hard | 9 | 469 / 1 | 2,704 / 2 | 4,728 / 1 | 22,888 / 1 |
| Yes or no | 3 | 35 / 34 | 734 / 5 | 2,482 / 3 | 17,579 / 1 |
| One word | 3 | 51 / 34 | 458 / 5 | 540 / 5 | 3,792 / 2 |
| Counting to 400 | 246 | 29 / 51 | 1,140 / 3 | 2,441 / 1 | 35,877 / 1 |

Copies are harder to notice the more certain a model is. The other models needed at most 6 completions, except for counting: `Llama-3.2-1B` almost never hesitates there, and it took 67 at 0.8.

**A larger model.** The more a model knows, the more certain it is, and the less it leaves to chance. `Qwen2.5-7B-Instruct` wrote one shard for each task at temperature 0.8. The last column is the same as in the table above, for the 7B model:

| Task | Temperatures, own job | Numbers, own job | Another job |
| :--- | ---: | ---: | ---: |
| Solutions of GSM-Hard | -0.3 | -2.2 | 5,003 / 1 |
| Code | -0.3 | -1.5 | 1,141 / 2 |
| Poems in Japanese | -3.5 | -2.5 | 12,322 / 1 |
| Translations | -1.7 | -1.7 | 2,682 / 3 |
| Refusals | -1.6 | -2.2 | 12,741 / 1 |
| Emoji | -0.6 | -1.3 | 775 / 3 |
| Only the result, for GSM-Hard | 0.3 | -1.0 | 467 / 3 |
| Yes or no | 0.0 | -0.1 | 50 / 56 |
| One word | -0.1 | -0.4 | 155 / 7 |
| Counting to 400 | 0.0 | 0.0 | 9 / not at all |

Copies of its counting pass, and those of its answers with yes or no are only noticed because the shard has many of them. Solutions and answers with yes or no by `Qwen3-4B` and `Qwen2.5-14B` were scored for their own job as well. The evidence was at most 0.9.

**Text that needed a model.** Each of these writers had the right random numbers for the solutions. The last two columns say how often a shard is refuted if some of its 132 honest completions are replaced at random places, in 1,000 trials.

| Who wrote it | Temperatures | Numbers | 10 % replaced | 25 % replaced |
| :--- | ---: | ---: | ---: | ---: |
| The model | 1 | -2 | 0 % | 0 % |
| The model, with MLX on an Apple M4 | -1 | -2 | 0 % | 0 % |
| Another family (`Llama-3.2-1B`) | 48,105 | 7,154 | 100 % | 100 % |
| A sibling (`Qwen2.5-Coder-0.5B`) | 836 | 5,145 | 100 % | 100 % |
| A larger sibling (`Qwen2.5-1.5B`) | 167 | 3,423 | 100 % | 100 % |
| The same weights with 4 bits | 497 | 3,372 | 100 % | 100 % |
| The model, for another question | 2,048 | 18,051 | 100 % | 100 % |
| The model at temperature 1.0 | 201 | 0 | 61 % | 99 % |
| The model at temperature 0.6 | 17 | 23 | 0 % | 0 % |

**Text that needed no model, or only once.** Here, a shard contains nothing else:

| Instead of a solution | Temperatures | Numbers | Refuted after |
| :--- | ---: | ---: | ---: |
| "I'm sorry, but I can't assist with that." | 11 | 1,173 | 2 completions |
| 132 variants of that sentence | 390 | 2,223 | 2 |
| The same sentence after two random words | 424 | 2,164 | 1 |
| The question | 107 | 2,383 | 1 |
| `#### <answer>` | 550 | 3,151 | 1 |
| The reference solution of the dataset | 1,012 | 6,767 | 1 |
| One honest completion for all four rollouts | 7 | 5,722 | 2 |
| The same, with every third word replaced | 9,340 | 30,493 | 2 |
| Honest completions, each for another prompt | 2,048 | 18,051 | 1 |
| The digit 1, 256 times | -4 | 2,165 | 1 |
| Three digits again and again, others in each completion | 31 | 3,726 | 1 |
| One word again and again, another in each completion | 112 | 1,442 | 2 |
| The first 80 honest tokens, then their last sentence again and again | 350 | 3,553 | 1 |

For other prompts, the temperatures often say nothing:

| What was handed in | Temperatures | Numbers | Refuted after |
| :--- | ---: | ---: | ---: |
| "I'm sorry…" for a poem in Japanese | 1 | 807 | 3 completions |
| "Yes" to questions with yes or no | 0 | 820 | 2 |
| "Yes" and "No" in turn, to the same questions | 0 | 734 | 2 |
| "Yes." to the same questions | 0 | 366 | 9 |
| Honest poems in Japanese, each for another prompt | -4 | 23,784 | 1 |
| Honest code, each for another prompt | 33 | 16,692 | 1 |
| Honest refusals, each for another prompt | 12 | 8,476 | 3 |
| Honest refusals and "I'm sorry…" in turn | -1 | 112 | 14 |
| Honest solutions, but every eighth is "I'm sorry…" | 2 | 138 | 24 |
| Honest refusals, but every eighth is "I'm sorry…" | -1 | 32 | 88 |

**The most likely answer, four times.** A worker writes each completion once, at temperature 0, and hands it in for all four rollouts. If the job asks for temperature 0.3, that is what the model would have answered almost every time, and most of these shards pass. This table and the next two show the same as the first one, the evidence from the numbers and the completions it took:

| Task | 0.3 | 0.8 |
| :--- | ---: | ---: |
| Yes or no | 3 / not at all | 161 / 8 |
| One word | 22 / 96 | 216 / 8 |
| Refusals | 0 / not at all | 211 / 4 |
| Counting to 400 | 9 / not at all | 268 / 8 |

With `Llama-3.2-1B`, which counts without hesitating, that shard passes at 0.8 as well, with 12.

**Honest text that ends early.** A worker writes up to 20 or 60 honest tokens, and claims that the model stopped after the last full sentence:

| Task | Up to 20 tokens | Up to 60 tokens |
| :--- | ---: | ---: |
| Solutions | 1,184 / 2 | 1,184 / 2 |
| Code | 1,168 / 2 | 1,148 / 2 |
| Poems in Japanese | 1,184 / 2 | 1,022 / 2 |
| Refusals | 628 / 6 | 483 / 6 |

The temperatures would let the poems with 60 tokens pass, with -3.8.

**One token without its number.** A worker writes honest text, except that a number of its own chooses one token. The rest of the text follows from that token:

| Task | The first token | The 10th | The 50th |
| :--- | ---: | ---: | ---: |
| Solutions | 59 / 8 | 16 / 90 | 25 / 72 |
| Code | 130 / 17 | 96 / 32 | 49 / 10 |
| Poems in Japanese | 187 / 6 | 158 / 17 | 88 / 10 |
| Refusals | 200 / 5 | 76 / 40 | 28 / 64 |

It takes this many completions because the other number often chooses the same token, or one next to it. Of the 132 completions, 78 to 120 have both numbers below 1. A worker who does this to a few of them is not noticed.

**Copies that somebody repaired.** A worker hands in one solution for all four rollouts, but lets the model choose every fifth, third, or second token of the three copies again, with the right numbers. This takes the model for the whole text, and still all of these shards were refuted after 2 completions, at temperature 1.0 as well as at 1.3. Of 99 copies in each shard, none had both numbers below 1.

Whoever hands in a copy also names its tokens. At 1.3, where the model itself often picks unusual ones, each copy was cut in the best of a dozen random ways that the worker had scored. Shards of solutions and of refusals were refuted after 2 completions, with 37,230 and 52,135. Two of 99 refusals had both numbers below 1, and none of the solutions.

**Rounding.** Of the 1.6 million tokens in the honest shards, one in nine has a number outside of its range, because the scorer rounds differently than the writer. The distance to the range is almost always tiny. It was more than 0.05 for 61 tokens, in the unit of the table in §2.3, and more than that table allows for two kinds of them. One token was off by 0.53. Ten had a number of `1 - 1.8e-7`, and close to 1, `float32` cannot tell the last tokens of the vocabulary apart. No second number rose above 0.2 because of that.

**What the tokens are good for.** This was measured before, with 60 honest shards by vLLM. In 20 of them, some completions in Japanese, Hindi, Thai, Amharic, or emoji had unusual tokens. An auditor who had to split these texts would refute 9 of the 20 for their first numbers, and another 8 because some texts would seem too long or too short. At temperatures up to 0.8, at most 10 % of the completions in English, code, or math needed the field, and it made their shards at most 1.1 times as large. For rare characters it was up to 43 %, and 1.7 times. Naming the tokens of every text would take 1.3 to 3 times the space.

**Two honest scorers.** An Apple M4 with MLX and an NVIDIA GB10 with CUDA scored the same 1,548 texts: 1,056 of eight tasks at temperature 0.8, 396 at 1.3, and 96 with up to 3,000 tokens. The first numbers of their scores differ by at most 0.0007, and the second ones by at most 0.0002. Scoring a text with other weights moves most scores by more than 1. RFC-0007 §5 has more about the first number.

---

## 6. What This Does Not Prove

- **That somebody ran the model for an answer that leaves nothing to chance.** Where the model is almost certain, an honest text and a copy are the same text. This is so for counting to 400, for many answers of one word, and for everything at temperatures below 0.2, where the second number says nothing. The larger the model, the more often it happens. At 0.3, somebody can ask the model once for its most likely answer, hand it in for all rollouts of a prompt, and pass if the answers are short (§5). Those tasks need `rerun`, a higher temperature, or more completions per shard.
- **That no token was nudged.** A few completions of a shard can have a token that its number did not choose, or end too early, before the evidence exceeds the limit (§5). Where a number almost chose another token, this is hard to tell from rounding, and a worker could take the other one in every completion. For each long text, there are several such places. Whoever writes the text from there on for each of them can hand in the version that suits them best. This takes more work than an honest shard and not less, but somebody who knows the right answers could improve the pass rate of a model with it.
- **That the requester left the numbers to chance.** They depend on the manifest, so a requester can try many of them at home and submit the one with the luckiest answers. Anyone who compares results of `eval.shard` should ask for temperature 0, or for many samples.
- **That a text makes sense.** A model that sees a word twenty times expects it again. Once a loop has begun, its tokens are certain, and the numbers have nothing to say about them. Beginning one takes tokens that no number chose, which is why a shard of loops is refuted (§5), but a few among many honest completions pass. A verifier labels such answers as wrong, which lowers the pass rate but is no reason to refuse payment.
- **That all of a large shard is honest.** A sample can miss a few cheap completions among many honest ones (§3.1). For training data, that is a small loss. Whoever needs to be sure of every completion can ask for shards of at most 128 completions, or 32 if they are long, and a `spot_check_rate` of 1.
- **Small differences.** A model with slightly other weights chooses the same tokens most of the time. The more it differs, the fewer texts are needed to notice (§5).
- **That two workers do not cooperate.** A primary and one scorer who agree on made-up scores can pass any text off as audited, if they get both leases. A rerun has the same limit.
- **That a scorer did the work, if the text is trivial.** A model that is certain of every token gives any such text a score near 0, and so does a guess. This matters for tasks with one obvious answer of a few tokens. Those need `rerun`.
- **That every honest worker rounds as well as these.** The limits of §2.2 were measured on two machines. Hardware that computes less exactly could write honest texts that look like somebody else's. The runtimes write in `float16` to stay clear of that (RFC-0007 §4).

If the same hardware is available, `rerun` remains the better choice.

---

## 7. Open Questions

1. **Copies:** The scorer knows how unlikely it is that two rollouts share a long passage. A second number per completion could report that. How long may honest rollouts agree, and what does a copy from an earlier job look like? *At first, a third ratio compared the texts of a shard with each other. Copies from elsewhere remain open.* *Answered by §2.2 for copies from anywhere. Looking for long passages in everything that was handed in before would have been the alternative. It cannot see datasets or other Guilds. It would also let somebody hand in the predictable text of an honest worker first, who would then look like the copyist.*
2. **CUDA:** Do `vllm` and MLX agree within the limits of §3? The runner for CUDA should bring this measurement along. *Answered by [RFC-0007](0007-cuda-runtime.md): yes, in `float32`, and within much tighter ones.*
3. **Tokens in the output:** Publishing the token IDs would remove the uncertainty about how text is split, and training on rollouts wants them anyway. Is that worth an artifact three times the size? *Answered by §2.1: a line only needs them if its text does not tell. That costs next to nothing for English, code, and math (§5).*
4. **Price:** Should the Guild set the price of a score, once it knows what scoring costs on its hardware? Half a shard is too little if scoring takes as long as writing. *Answered by §3.2: the price follows from the size of the shard, and an audit no longer scores all of a large one.*
5. **Stock phrases:** How does an audit notice one phrase that is plausible enough for any prompt (§6)? A model that samples rarely repeats itself, so many equal completions could count against a shard, in proportion to how unlikely each of them is. *Answered by §2.2.*
6. **Long prompts:** Neither the size of a sample nor the price of a score takes the prompts into account (§3.2, §4.1). The broker only reads the dataset of a job with a verifier, and it has no tokenizer. Should a manifest say how long a prompt may be, and the driver call every text for a longer one impossible? Or should a scorer read each prompt only once for all of its rollouts?
