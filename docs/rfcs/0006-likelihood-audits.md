# RFC-0006: Audits by Likelihood

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0001](0001-protocol.md) §6.2, [RFC-0002](0002-single-guild-broker.md) §2, §3, §5, [RFC-0003](0003-runners.md) §2, §4, [RFC-0004](0004-verifiers.md) §3. Replaces RFC-0004 §5 and answers its open question 1.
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
- `copied`: the likelihood if parts of the text were copied from what comes before them in the shard, divided by the likelihood at `T` (§2.2)

The **score** of a completion consists of two numbers. The first is the logarithm of the mean of `hotter` and `colder`, the second is the logarithm of `copied`. For a text that the model wrote, each ratio has an expected value of at most 1, whatever the model, the prompt, the length, and the completions before it. Each of the two numbers is therefore 10 or more for at most one in 22,000 texts of the model, since `e^10 = 22,026`.

The two are not combined, because scorers have to prove that they did the work (§3). In a long honest text, `hotter` and `colder` are almost 0, and how close they are to it takes the model to find out. If a completion repeats nothing, not even the beginning of the one before, `copied` is 1/3, which anybody can guess. The mean of all three would then be about 1/9, whatever the model says.

A few cases need a rule of their own:

- **Greedy decoding.** At temperature 0, any deviation would have probability 0, although rounding can swap two tokens that are equally likely. Below 0.2 the runtime scores at 0.2 and only `hotter` counts. Rollouts of a prompt are then the same, or nearly so. Copies prove nothing, and the second number is 0.
- **Tokens.** One text can be written with different tokens, and a model does not always choose those that its tokenizer would. Read with the wrong ones, honest text can look almost impossible (§5). A line of the output therefore has the `tokens` of its text, unless they are just those that the tokenizer makes of it. Whoever reads an output without tokens uses the tokenizer.
- **The end.** A completion with `finish_reason: "length"` skips the decision to stop.
- **Impossible texts.** If the model cannot have written a completion, its first number is 1000 and the second 0. This is so if its tokens do not give its text, if they are too many or too few, if the model does not have one of them, and if one of them would have ended the text earlier. The limit ends a text after exactly `max_tokens` tokens, and a model that stops has written fewer.

### 2.2 Copies

The temperatures say little about a short text, and nothing about whether a text is new. A shard with one stock phrase for every prompt would pass, and so would one with the same honest answer for all rollouts of a prompt.

Imagine two **copyists** who repeat what the shard says already. Both look for places where the last ten bytes of the text occurred before, in an earlier completion or further up in the same one.

- The first one **guesses**. It writes one of the tokens that followed at these places, each as often as it did.
- The second one **reads**. It goes to the last of these places and reads on from there. The model has to choose a token that continues the text like it continues at that place, and it does not matter which. When the text goes another way, this copyist is lost and looks for the last ten bytes again.

A copyist who finds no place leaves the token to the model.

Now let the model and the two copyists write a text together: each of the three may begin, and after each token the pen goes to one of the other two with a probability of 1/32. `copied` compares how likely the text is under this arrangement with how likely it is if the model writes alone.

For each token `t`, the copyists are ahead of the model by

```text
c(t) / p(t)   the one who guesses
1 / P         the one who reads, or 0 if t does not continue the text like that
1             if they have no place
```

where `p(t)` is the probability that the model chooses `t`, `c(t)` the share of the places at which `t` followed, and `P` the probability that the model chooses **any** token that continues the text like at the second copyist's place. This has four useful properties:

- **Honest repetition is free.** The copyists are other ways to write texts, and on average none explains the model's own texts better than the model does. If a model answers "Yes" to almost everything, a hundred times "Yes" is as likely from the model as from a copyist.
- **A copy counts by how unlikely it is.** A phrase that the model would write once in 10,000 times is evidence from its second occurrence on, whether it is a whole completion, a beginning, or an ending. After something new, a copyist needs ten bytes of the phrase to recognize it. If several phrases take turns, or if they are mixed with honest answers, the one who guesses expects each of them as often as it came.
- **A loop counts if the model did not expect it.** Small models do write loops, but then each round is likely.
- **It does not matter which tokens a copy has.** Whoever hands one in may cut " the" into " t" and "he", or cut it elsewhere each time. The one who guesses is wrong then, but for the one who reads, all of these continue the text in the same way. `P` includes them, and this copyist stays ahead with every piece (§5, "Copies in other tokens").

Neither copyist is enough. One who only guesses does not recognize copies that were cut. One who only reads expects the text to begin like the one before, and most of what speaks against a stock phrase is often its first word (§5, "Copies that take turns").

The details are part of the rule, because every scorer has to arrive at the same number:

- Completions are compared in the order of the output. Those with 1000 as their first number are left out.
- A token can end within a character, so the text consists of the bytes of the tokens here, and not of the published characters.
- A place is one where a token follows, or the end if the model stopped there. The end of a text that the limit cut off is none. Copies that were cut into other tokens are still found, because the one who reads does not need another place until it is lost.
- Less than ten bytes after the beginning of a completion, the places are in those that begin with the same bytes. At the very beginning they are all beginnings, and the last of them is that of the completion before.
- Something continues the text at a place only as far as the text is known there. The end of a completion is continued by the tokens that end a text, and by no others.
- Some models have tokens that stand for nothing. They continue the text like at any place, and the one who reads stays where it is. Otherwise they would be a way to get past it. Right after such a token, the last place with the same ten bytes is the one before it, where nothing else follows yet. If the one who reads is looking for a place, it has to wait for one more token. For the one who guesses, the token counts like any other that followed.
- `p(t)` and `P` are at least `1e-30`. Which token ended a text is unknown, so for the end `p(t)` includes all that could have.
- The copyists remember the whole shard. If they forgot anything, a worker could write the first rollouts of a prompt and repeat them as soon as they are forgotten. For the largest shard that §4.1 allows, with 128 texts of 32,768 tokens, the search takes one to two minutes and 0.9 GB. Collecting the tokens that belong to `P` takes another four minutes if everything is a copy.

### 2.3 A Shard

The **evidence** against a shard is

```text
sum over all completions of ln(1 + (e^s - 1) / 32)
```

where `s` is either the first or the second number of each score. The shard **does not fit the model** if one of these two sums exceeds `ln(2,000,000) = 14.5`.

For an honest shard, each term has an expected value of at most 1 before taking the logarithm, given the completions before it, and so has their product. By Markov's inequality, each sum of an honest shard is above the limit at most once in two million times, and one of them at most once in a million times. This is a bound and not an estimate. It takes for granted that the writer sampled with the probabilities that the scorer computes, which is true except for rounding (RFC-0007 §4).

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
{"ahead":[[1,1],[0.5,3.198131],[0,1]],"hotter":-0.31,"colder":0.12}
```

`ahead` says for each token by how much the two copyists are ahead of the model (§2.2), and for the end if the model stopped. `hotter` and `colder` are logarithms. A text that the model cannot have written gets `null`. The driver is the same for every runtime, and `hearthd` turns its answers into scores, so the rules of §2 exist only once.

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

- **That a text is new.** Copies are only noticed within a shard. A worker can hand in a text from another shard, from an earlier job, or from a dataset that somebody published. Every copy is as likely as the original. A rerun with exact comparison catches this, a likelihood audit does not (§7, question 1).
- **That a shard of a few short texts is honest.** The first use of a stock phrase has nothing to be compared with, and it takes a few more to reach the limit (§5). A job that wants such phrases to be found needs more completions per shard.
- **That an answer belongs to its prompt, if the honest answers are much alike.** Real refusals, short programs, or poems, collected once and handed in for other prompts, pass even in a full shard, because the model could have written them there as well (§5). Solutions of math tasks do not. If it matters which prompt an answer belongs to, a job needs a verifier that can tell, or `rerun`.
- **That a text makes sense.** A model that sees a word twenty times expects it again, so a loop is likely once it has begun, and small models do write loops. If every completion repeats another word, only the words that surprise the model speak against the shard. A full shard of random words is refuted, but not one of words that the model takes to easily, and a dozen such completions among honest ones often pass. The worker is paid for them. A verifier labels such answers as wrong, which lowers the pass rate but is no reason to refuse payment.
- **Small differences.** Weights with 8 instead of 4 bits write text that the 4-bit model finds normal. A worker who replaces one word is not caught either. A copy in which the model chose every second or third token again may pass at temperatures of 1 and above, if the worker picks those that do (§5). That still takes the model for the whole text, so there is little to save. The more a model differs, the fewer texts are needed to notice.
- **That two workers do not cooperate.** A primary and one scorer who agree on made-up scores can pass any text off as audited, if they get both leases. A rerun has the same limit.
- **That a scorer did the work, if the text is trivial.** A model that is certain of every token gives any such text a score near 0, and so does a guess. This matters for tasks with one obvious answer of a few tokens. Those need `rerun`.
- **That nobody chose among honest texts.** Writing eight completions and handing in the best four costs more work instead of less, but it raises the pass rate.

If the same hardware is available, `rerun` remains the better choice.

---

## 7. Open Questions

1. **Copies:** The scorer knows how unlikely it is that two rollouts share a long passage. A second number per completion could report that. How long may honest rollouts agree, and what does a copy from an earlier job look like? *Answered by §2.2 for copies within a shard: a third ratio does it, without a limit for the length. Copies from elsewhere remain open. The broker has seen all shards of a job and could look for long passages that two of them share, but it does not know how likely those are.*
2. **CUDA:** Do `vllm` and MLX agree within the limits of §3? The runner for CUDA should bring this measurement along. *Answered by [RFC-0007](0007-cuda-runtime.md): yes, in `float32`, and within much tighter ones.*
3. **Tokens in the output:** Publishing the token IDs would remove the uncertainty about how text is split, and training on rollouts wants them anyway. Is that worth an artifact three times the size? *Answered by §2.1: a line only needs them if its text does not tell. That costs next to nothing for English, code, and math (§5).*
4. **Price:** Should the Guild set the price of a score, once it knows what scoring costs on its hardware? Half a shard is too little if scoring takes as long as writing.
5. **Stock phrases:** How does an audit notice one phrase that is plausible enough for any prompt (§6)? A model that samples rarely repeats itself, so many equal completions could count against a shard, in proportion to how unlikely each of them is. *Answered by §2.2.*
