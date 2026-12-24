# RFC-0004: Verifiers for Generated Text

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0001](0001-protocol.md) §6, [RFC-0003](0003-runners.md) §4. Answers open question 2 of RFC-0003.
- **Amended by:** [RFC-0006](0006-likelihood-audits.md) (audits between workers with different hardware)
- **Scope:** Labeling completions as right or wrong so that nobody has to trust the label

---

## 1. Problem Statement

`rl.rollout` exists to produce completions **with a reward**. RFC-0001 promises that a verifier computes the reward deterministically and that anyone can repeat the computation. Nothing did so far, which blocked two things:

1. No `rl.rollout` job could run.
2. `scheduling.tolerance` compares a metric, but no runner computed one. Workers with different hardware could not audit each other.

This RFC defines what a verifier is, who runs it, and the first one: `hearth.verifiers.numeric_answer_v1`.

---

## 2. What a Verifier Is

A verifier is a pure function from a completion and the expected answer to *passed* or *failed*. It is part of Hearth's source, not something a job brings along, so it cannot run foreign code.

```toml
[workload]
verifier = { name = "hearth.verifiers.numeric_answer_v1", answer_field = "target" }
```

- `name` selects a verifier. Unknown names make the manifest invalid.
- `answer_field` is the field of a dataset item that holds the expected answer.

`rl.rollout` requires a verifier, `data.synth` and `eval.shard` may have one, and `train.local_step` cannot, because it generates no text.

**A name never changes its meaning.** Published labels depend on it. A verifier that would label any completion differently gets a new name.

---

## 3. Who Runs It

Both the worker and the broker do, with the same code.

1. **At submission** the broker downloads the dataset, checks it against `dataset_sha256`, and stores the expected answer of every item. A job is refused if any item has no answer that the verifier can read. This also catches a wrong `dataset_items` before a volunteer spends time on it.
2. **The worker** labels each completion. The output lines from RFC-0003 §4 gain a field, and the receipt reports the share of completions that passed:

   ```json
   {"item":0,"rollout":0,"text":"... \\boxed{18}","finish_reason":"stop","passed":true}
   ```

   ```json
   {"pass_rate": 0.25}
   ```

3. **When a receipt arrives** the broker takes the text, the tokens if there are any, and the finish reason of every line, builds the output again, and compares it with the uploaded one **byte for byte**. It accepts the receipt only if both are equal and the metrics are exactly those it computed.

Audits cover a sample of the shards. The broker's check covers all of them, because it costs almost nothing. A wrong label, a missing completion, or an extra field therefore never reaches an artifact, whether or not the shard is audited.

A receipt that fails is refused like any other that does not match its lease: nobody is paid, and the shard goes to someone else.

The broker needs outbound access to the Hugging Face hub for jobs with a verifier. Datasets are limited to `max_dataset_bytes` in the Guild's policy and downloaded one at a time.

---

## 4. `hearth.verifiers.numeric_answer_v1`

A completion passes if its final answer is the expected number.

### 4.1 Finding the Answer

The first rule that applies decides.

1. **A marked answer.** Either the last `\boxed{…}`, or the last line that consists of `####` and a number, whichever comes later in the text.
2. **The last number in the text**, if the model finished by itself (`finish_reason` is `stop`). Digits inside a name (`x2`) or an exponent (`m^2`) do not count.
3. Otherwise there is no answer, and the completion fails.

A box must contain exactly one number. It may add a unit, a currency sign, or a name, as in `x = 5 \text{ km}`, but no arithmetic: `\frac{1}{2}`, `2^{3}`, and `1 \text{ or } 2` are no answers. If the last box cannot be read, the completion fails. An earlier box or another number is not used instead.

Two of these rules come from looking at 400 completions of a small model:

- `####` marks the answer in GSM8K, but models also write headings with it. That is why nothing but a number may follow.
- 60 % of the completions hit the limit of 400 tokens. The last number of such a text is an intermediate result, and in three cases it happened to equal the answer.

### 4.2 Reading a Number

An optional minus sign, digits with optional thousands separators (`,`, `{,}`, `\,`, `,\!`), a decimal fraction, and an exponent such as `e-3`. A currency sign may come before or after the minus sign. A minus sign directly after a letter, digit, or closing bracket subtracts. `50%` is 50.

### 4.3 Comparing

Both numbers are rounded to 15 significant digits. This removes the noise of binary fractions: a dataset that says `3244047.0999999996` means `3244047.1`. The answer is right if

- the two are equal, or
- it is the expected value rounded to the decimals it shows, and it shows at least two decimals and two significant digits.

For `14053029.666…`, both `14053029.67` and `14053029.6667` pass, while `14053029.7` and `14053030` fail.

### 4.4 Expected Answers

The dataset gives either a JSON number, or a text that is a number or marks one by the first rule of §4.1. Nothing is guessed: `"She has 18 eggs"` is not a readable answer, `"… #### 18"` is.

### 4.5 Limits

It reads what a text says last, not what it means. "Tom pays $120 for 4 car washes" is read as 4. Asking for a marked answer in the prompt avoids that.

---

## 5. Audits by Pass Rate

*Removed by [RFC-0006](0006-likelihood-audits.md).* This section let workers with different hardware audit each other by comparing pass rates. Anyone who knows the pass rate of a model could satisfy such an audit with invented text.

---

## 6. What This Does Not Prove

A verifier shows that a label fits its text. It does not show that **the model named in the job wrote the text**. Datasets and their answers are public, so a dishonest worker can write `#### 18` without running anything.

Audits catch this: by repeating the work on the same hardware, or by computing how likely the text is on any other ([RFC-0006](0006-likelihood-audits.md)).

---

## 7. Open Questions

1. **Invented text:** How can an auditor with other hardware tell whether the model wrote a text? *Answered by [RFC-0006](0006-likelihood-audits.md).*
2. **Version skew:** With a second verifier, a broker could lease a job to a worker that does not know it yet. Should workers list their verifiers, as they list runtimes?
3. **More verifiers:** Which come next? Symbolic equivalence needs a computer algebra system, and unit tests run code that a model wrote. Both need a sandbox like the one in RFC-0003.
