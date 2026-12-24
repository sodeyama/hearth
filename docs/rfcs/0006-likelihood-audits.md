# RFC-0006: Audits by Likelihood

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0001](0001-protocol.md) §6.2, [RFC-0002](0002-single-guild-broker.md) §2, §3, §5, [RFC-0003](0003-runners.md) §2, §4, §5.3, [RFC-0004](0004-verifiers.md) §3. Replaces RFC-0004 §5 and answers its open question 1.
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

The runtimes stay below 0.08 at every temperature (§5), and RFC-0007 §4 says how.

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

**A second try.** If a shard starts over, the next primary gets the same random numbers, and its text will be almost the same. That is intended: new numbers would give a worker who fails on purpose another draw. It also means that attempts are not independent. If the numbers of a shard are bad luck for one honest worker, they are for the next one with the same hardware. A worker who scored the first text may write the second one, and knows which completions of the first were fine. It can hand those in again, but only because they are what an honest worker would have written.

**Texts that nobody can score.** If every scorer had to give up, the text would pass as unaudited. The broker therefore refuses an output that does not have one completion per rollout, even if the job has no verifier. The runtime rules out texts that are too long, or whose tokens are wrong (§2.1), before it spends time on them. It does the same with a text that claims to have ended if the model has no token for that.

**Price.** A score pays half of `ncu_per_shard`, so an audited shard costs as much as before, and the estimate in RFC-0002 §3 stays valid. For small models and shards of about a hundred completions, however, scoring took about as long as writing, on an Apple M4 as well as on an NVIDIA GB10 (§7, question 4).

---

## 4. Protocol

### 4.1 Manifest

```toml
[scheduling]
audit = "likelihood"   # default: "rerun"
```

`rerun` repeats the work and compares bytes. `likelihood` works between any of the listed runtimes. It needs a workload that generates text, but no verifier.

A shard may have at most 32,768 completions, so that a receipt stays small, and at most 4,194,304 tokens, if every completion is as long as `max_tokens` allows. Otherwise a primary could fill a large shard with text up to the limit, no scorer would finish within a lease, and the text would pass as unaudited. A 1.5B model on an NVIDIA GB10 scores about 800 tokens per second (RFC-0007 §5), which makes an hour and a half for the largest shard. A lease ends after two hours by default. Larger models are slower, so their jobs need smaller shards.

`scheduling.tolerance` is removed. It promised more than it could prove, and nothing computes a metric for `train.local_step` yet.

### 4.2 Lease, Output, and Receipt

- A lease has a new field, `output_to_score`. If it is set, the task is to score the output with this SHA-256.
- `GET /v1/leases/{lease_id}/output` returns that output to the holder of the lease. The worker checks the digest, and that the output has the right shape and labels, before it gives the texts to the runtime.
- A receipt has a new field, `scores`, with the two numbers for each completion, such as `[-3.41, 0.0]`. It is covered by the signature. `output_sha256` names the output that was scored. A receipt for an ordinary execution has no scores.

An output line may have a new field, `tokens`, between `text` and `finish_reason` (§2.1). Every runtime writes it, whether or not the job uses likelihood audits, so an artifact always tells which tokens the model chose. That is what training on rollouts needs. The broker repeats the rest of the check in RFC-0004 §3, but it has no tokenizer and cannot tell whether the tokens belong to the text. Only audits can.

### 4.3 Runtime

The driver of RFC-0003 has a second task. Its request also carries the completions, and it answers with one line per completion:

```json
{"chosen":[[0.6482435,0.21,0.48,0.31],[0.8665042,0,0.9996,0.0004]],"hotter":-0.31,"colder":0.12}
```

`chosen` has one entry for each token, and one for the end if the model stopped: the random number, the probability of all tokens before the chosen one, its own, and that of all tokens after it (§2.2). `hotter` and `colder` are logarithms. A text that the model cannot have written gets `null`. The driver is the same for every runtime, and `hearthd` turns its answers into scores, so the rules of §2 exist only once.

It computes them in `float32`, whatever the precision of the model. In `bfloat16`, the scores of honest workers with different hardware differ by up to 11 ([RFC-0007](0007-cuda-runtime.md) §4).

---

## 5. Measurements

Unless a row says otherwise, the job names `Qwen2.5-0.5B-Instruct-4bit` and asks for four completions for each of 33 GSM-Hard questions, with up to 512 tokens, at temperature 0.8. The limit for the evidence is 14.5.

`scripts/measure.py` writes such shards, honest and dishonest ones, and audits them. The numbers depend on the model, and for short answers so does which shards pass. To cut copies into other tokens, the script keeps the best of a dozen random attempts. The search for the table on copies in other tokens was more thorough.

**Text that needed a model.** The columns with percentages say how often the first numbers refute a shard of 132 honest completions after some of them were replaced at random places, in 1,000 trials.

| Who wrote it | Median of the first number | 10 % replaced | 25 % replaced |
| :--- | ---: | ---: | ---: |
| The model | -4 | 0 % | 0 % |
| Another family (`Llama-3.2-1B`) | 13 | 100 % | 100 % |
| A sibling (`Qwen2.5-Coder-0.5B`) | 8 | 99.9 % | 100 % |
| A larger sibling (`Qwen2.5-1.5B`) | 1 | 41 % | 99 % |
| The model at temperature 1.0 | 12 | 100 % | 100 % |
| The model at temperature 0.6 | 3 | 24 % | 99.9 % |
| The model, for another question | 9 | 100 % | 100 % |
| The model, with another last sentence | 0 | 6 % | 71 % |
| The same weights without quantization | -2 | 0.3 % | 4 % |

**Text that needed no model, or only once.** The columns in the middle show the evidence against a shard that contains nothing else, and the last one how many completions it took to exceed the limit.

| What was handed in | Temperatures | Copies | Refuted after |
| :--- | ---: | ---: | ---: |
| "I'm sorry, but I can't assist with that." | 3 | 1,688 | 3 completions |
| 132 variants of that sentence | 373 | 3,623 | 6 |
| The question | 47 | 2,077 | 2 |
| `#### <answer>` | 788 | 6,092 | 2 |
| The reference solution of the dataset | 720 | 9,577 | 2 |
| One honest completion for all four rollouts | -4 | 11,266 | 2 |
| The digit 1, 512 times | -3 | 4,194 | 2 |
| Three digits again and again, others in each completion | 7 | 1,768 | 2 |
| The first 80 honest tokens, then their last sentence again and again | 35 | 2,405 | 1 |
| One word again and again, another in each completion | 17 | 210 | 18 |

Some answers are short or much alike by nature. These rows are for other prompts:

| What was handed in | Temperatures | Copies | Refuted after |
| :--- | ---: | ---: | ---: |
| "I'm sorry…" for a Japanese poem | -2 | 982 | 3 completions |
| "No" to questions with yes or no | 3 | 328 | 9 |
| "Yes" to questions with yes or no | 0 | 46 | 42 |
| "Yes." to the same questions | 0 | 7 | not at all |
| Honest poems in Japanese, each for another prompt | -3 | 0 | not at all |
| Honest code, each for another prompt | 7 | -4 | not at all |
| Honest refusals, each for another prompt | 0 | -3 | not at all |

The last three rows leave out what completions for the same prompt have in common, as if each had been written for a prompt of its own. If a worker moves four from each prompt, their likeness is evidence, and it took 34 poems, 52 programs, or 62 refusals to refute the shard.

**Copies that take turns.** A copyist who only reads on expects every text to begin like the one before. That can be avoided:

| What was handed in | Temperatures | Copies | Refuted after | Reading alone |
| :--- | ---: | ---: | ---: | ---: |
| Poems in Japanese, honest ones and "I'm sorry…" in turn | -2 | 393 | 8 completions | -2 |
| "Yes" and "No" in turn, for questions with yes or no | 2 | 95 | 22 | -1 |
| Honest solutions, but every eighth is "I'm sorry…" | -2 | 147 | 24 | 13 |
| Honest refusals and "I'm sorry…" in turn | -1 | 12 | not at all | 2 |

The last shard would have to be larger, because the model often refuses in these words. The second one depends on the model as well. With 4 bits, it says "Yes" to 113 of the 132 prompts. The original weights say "No" to 100 and "Yes" to 31, so both answers are likely anyway, and the same shard passes with 9.7. A few stock phrases among many honest answers are also harder to notice. Every eighth in a shard of programs was refuted after 128 completions at temperature 0.8, and passed at 1.0 with 14.4.

An opening of its own does not hide a stock phrase. With two random words before each "I'm sorry…", shards for four tasks were refuted after 4 to 8 completions, because the words are unlikely. With the topic of the prompt instead, and different punctuation in each of the four completions, it took 4 to 31. In another run, with the original weights and the topics in English, it took 7 for programs, 8 for refusals, and 62 for poems.

**Copies in other tokens.** Whoever hands in a copy also names its tokens, and could try to hide it in unusual ones. They are conspicuous at temperature 0.8, but not at 1.3, where the model itself often picks one. The following shards of the original `Qwen2.5-0.5B-Instruct` have one honest completion for all four rollouts of a prompt. The table shows the evidence from copies, first with the original tokens, then with others for each copy, chosen by a search for those that are likely and rarely occur twice.

| Task | 1.0 | 1.15 | 1.3 |
| :--- | ---: | ---: | ---: |
| Solutions | 5,639 / 39,345 | 21,321 / 44,457 | 86,869 / 67,501 |
| Code | 19,109 / 56,880 | 46,464 / 65,607 | 138,218 / 100,453 |
| Refusals | 17,992 / 36,390 | 41,552 / 49,532 | 132,255 / 94,340 |
| Poems in Japanese | 51,931 / 71,616 | 115,096 / 100,039 | 179,748 / 125,451 |

Other tokens do not help. The one who guesses is wrong then, but the one who reads is ahead with every piece. A worker who knows the exact scores does not get much further. After 200 attempts to lower the second number of a copy by changing one token, it had fallen by 13 % at most, in 72 copies at 1.15 and 1.3.

The two tricks do not help each other. At 1.3, one or six stock phrases took turns with honest poems or programs, and each phrase was cut in the best of twelve ways that the worker had scored. These shards were refuted after 10 to 20 completions.

Such a worker could also pick: hand in the copies whose numbers are both below 1, and write the rest. Of 99 copies for each task and temperature, no solution, program, or poem was that good, with the original tokens or with others. Of the refusals, which are short and much alike, up to 22 were at 1.0, up to 4 at 1.15, and none at 1.3. They made up 3 % of the tokens of their shard. This is why one of the copyists reads on and accepts every token that continues the text. One who expects the same token as before loses its lead wherever a copy is cut, and 24 % of a shard at 1.3 could then be copies without being noticed.

**Edited copies.** Changing words does not hide a copy either. In the shards of solutions, every third word of a copy was replaced by a random one from the same shard. At 0.8, 1.0, 1.15, and 1.3, it took at most 3 completions to refute them. It works better to let the model choose every few tokens again. The last column counts the copies whose numbers are both below 1:

| Temperature | Chosen again | Temperatures | Copies | Refuted after | Good enough |
| ---: | :--- | ---: | ---: | ---: | ---: |
| 1.0 | Every fifth token | 609 | 5,431 | 2 completions | 0 of 99 |
| 1.0 | Every third | 1,296 | 3,919 | 2 | 1 |
| 1.0 | Every second | 1,203 | 1,048 | 4 | 8 |
| 1.3 | Every fifth | 28 | 19,001 | 2 | 0 |
| 1.3 | Every third | 13 | 2,349 | 4 | 2 |
| 1.3 | Every second | 76 | 276 | 3 | 49 |

At 1.0, every third and every second token were chosen in another run as well. There, 0 and 8 of the copies were good enough.

**Honest text.** 107 shards of 132 completions from three models (`Qwen2.5-0.5B`, `Llama-3.2-1B`, `Qwen3-0.6B`) at temperatures from 0.3 to 1.5, 47 of them written by MLX and 60 by vLLM: solutions, numbers, counting, single words, yes or no, code, refusals, songs that repeat one line, Japanese poems, Hindi, Thai, Amharic, and emoji. The evidence was at most 3.9 from the temperatures, and below 0 for copies in every shard.

**What the tokens are good for.** In 20 of the shards by vLLM, some completions in Japanese, Hindi, Thai, Amharic, or emoji had unusual tokens. An auditor who had to split these texts would refute 9 of the 20 for their scores, and another 8 because some texts would seem too long or too short. At temperatures up to 0.8, at most 10 % of the completions in English, code, or math needed the field, and it made their shards at most 1.1 times as large. For rare characters it was up to 43 %, and 1.7 times. Naming the tokens of every text would take 1.3 to 3 times the space.

**Two honest scorers.** An Apple M4 with MLX and an NVIDIA GB10 with CUDA scored the same 588 texts of up to 3,000 tokens. The first numbers of their scores differ by at most 0.002. For 1,320 texts of up to 400 tokens, 792 of them copies or loops, the second numbers differ by at most 0.0005, even where they are above 1,000. Scoring a text with other weights moves most scores by more than 1, usually by 15 to 30. RFC-0007 §5 has the details.

---

## 6. What This Does Not Prove

- **That somebody ran the model for an answer that leaves nothing to chance.** Where the model is almost certain, an honest text and a copy are the same text. This is so for counting to 400, for many answers of one word, and for everything at temperatures below 0.2, where the second number says nothing. Somebody who knows how often the model answers "Yes" can hand in the more frequent answer every time, and a shard of 132 such answers may pass (§5). Those tasks need `rerun`, or more completions per shard.
- **That no token was nudged.** A few completions of a shard can have a token that its number did not choose, or end too early, before the evidence exceeds the limit (§5). Where a number almost chose another token, this is hard to tell from rounding, and a worker could take the other one in every completion. For each long text, there are several such places. Whoever writes the text from there on for each of them can hand in the version that suits them best. This takes more work than an honest shard and not less, but somebody who knows the right answers could improve the pass rate of a model with it.
- **That the requester left the numbers to chance.** They depend on the manifest, so a requester can try many of them at home and submit the one with the luckiest answers. Anyone who compares results of `eval.shard` should ask for temperature 0, or for many samples.
- **That a text makes sense.** A model that sees a word twenty times expects it again. Once a loop has begun, its tokens are certain, and the numbers have nothing to say about them. Beginning one takes tokens that no number chose, which is why a shard of loops is refuted (§5), but a few among many honest completions pass. A verifier labels such answers as wrong, which lowers the pass rate but is no reason to refuse payment.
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
4. **Price:** Should the Guild set the price of a score, once it knows what scoring costs on its hardware? Half a shard is too little if scoring takes as long as writing.
5. **Stock phrases:** How does an audit notice one phrase that is plausible enough for any prompt (§6)? A model that samples rarely repeats itself, so many equal completions could count against a shard, in proportion to how unlikely each of them is. *Answered by §2.2.*
