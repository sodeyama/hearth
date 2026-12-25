# RFC-0007: The CUDA Runtime

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0003](0003-runners.md) §5.1, [RFC-0006](0006-likelihood-audits.md) §3, §4.3, §5. Answers open question 4 of RFC-0003 and open question 2 of RFC-0006.
- **Scope:** How a worker with an NVIDIA GPU turns a lease into output, and what it takes for its scores to match those of a Mac

---

## 1. Problem Statement

RFC-0003 describes a runtime for Apple silicon: Python packages in a sandbox of macOS. On Linux, the usual way to ship CUDA software is a container image. Three questions follow:

1. Which part of the work belongs to the image, and which to `hearthd`?
2. What does the container have to forbid so that it is no weaker than the sandbox on macOS?
3. RFC-0006 lets workers with different hardware audit each other if their scores match. Do they match between CUDA and Metal?

The threats are those of RFC-0003 §1.1. The division of labor in RFC-0003 §2 and the checks of inputs in §3 apply without change.

---

## 2. One Driver, Two Backends

Runtimes have to agree on more than arithmetic. If one of them adds a space to a chat template, or decodes a token differently, then an honest text looks as if somebody else wrote it.

All decisions about text are therefore made in one driver that every runtime shares: the chat template, the tokens that end a text, how tokens become text and text becomes tokens, and which texts the model cannot have written. The driver uses the tokenizer of `transformers` and nothing of the engine below it. A runtime adds a **backend**, which only runs the model on lists of tokens.

Engines also have limits of their own. vLLM refuses texts that are longer than the context a model was trained for, and the others do not. The backend raises that limit, because a shard that runs on one worker should run on all.

| | Writes text with | Scores text with |
| :--- | :--- | :--- |
| `mlx-lm` | `mlx-lm` | `mlx-lm` |
| `vllm` | vLLM | `transformers`, from the same image |

vLLM reports the probabilities of a few tokens at one temperature. A score needs those of the whole vocabulary at three, so it takes a plain forward pass.

A reference such as `hearth/vllm@sha256:…` is the SHA-256 of a runtime definition, as in RFC-0003 §5.1. Here the definition contains

1. the digest of the image, which is the official one of vLLM for x86-64 and Arm,
2. the driver and the backend,
3. the environment variables.

The image is used as it is. The driver and the backend are part of the `hearthd` source and are mounted into the container, so nobody has to build, publish, or trust another image. `hearthd runtime install` downloads the image; Docker checks it against the digest.

---

## 3. The Container

| Restriction | Why |
| :--- | :--- |
| No network | Nothing can be sent or downloaded |
| Read-only file system; the runtime and the model are mounted read-only | A compromised run cannot change the next one |
| 4 GB of temporary files, in memory | CUDA kernels are compiled to a file and then loaded, so this is not `noexec` |
| An unprivileged user, no capabilities, no new privileges | Root in a container is root for the kernel |
| Memory for the model and 8 GB more, no swap, 1,024 processes | A bug should not take the machine down |
| The first GPU and no other | The rest belongs to somebody else |
| Docker never downloads the image during a run, and logs nothing | Prompts and output would pile up on the disk |

The user is the owner of the mounted files, because others may not be able to read them, or `nobody` if they belong to root.

**Ending a run.** A container belongs to the Docker daemon, so it survives the command that started it. When the lease ends, `hearthd` first kills that command, which could otherwise still start the container, and then removes the container. If `hearthd` itself is gone, the driver notices that its standard input was closed and stops. If the driver does not do that either, the first process of the container kills everything after 24 hours. No signal from inside can stop that process. A compromised runtime could still get around this last step on systems where any process may trace others of the same user.

**Docker.** Whoever may talk to the Docker daemon can become root on the machine. This applies to `hearthd` and not to the container, but it is more than the worker on a Mac may do. A worker should have a user of its own. Podman would avoid this and has not been tested, so `hearthd` only calls `docker`.

**The GPU's memory.** Docker cannot limit it. The backend asks for no more than the worker offers, but a compromised runtime could take it all until the lease ends.

---

## 4. Precision

Models are published in `bfloat16`, which has 8 bits for the digits of a number. Rounding is part of the computation, and each kernel rounds in other places. Both halves of an audit suffer from that: two scorers may arrive at different numbers, and a writer may choose a token that the scorer would not have.

**Scores.** Two honest workers scored the same 132 texts of `Qwen2.5-1.5B-Instruct`, one with MLX on an Apple M4 and one with `transformers` on an NVIDIA GB10:

| Computed in | Median difference | Largest difference |
| :--- | ---: | ---: |
| `bfloat16` | 0.7 | 11.2 |
| `float32` with tensor cores in lower precision (TF32) | 0.001 | 0.009 |
| `float32` | 0.00003 | 0.0003 |

In `bfloat16`, 50 of the 132 pairs differ by more than 1, and one text got a score of -1 on the Mac and of 10 on the GB10. Honest workers would have lost tie-breaks.

**Runtimes compute scores in `float32`.** The weights stay as they are, and each module widens its own just before it runs, so this costs little memory. For a 7B model whose weights take 14.2 GiB, the peak was 16.7 GiB for texts of 256 tokens, and 18.3 for one of 16,384. The `min_vram_gb` of a job has to leave that much room, or nobody can score its texts and they pass as unaudited. `vllm` turns TF32 on for writing, so scores are computed in a process of their own.

**Text.** Audits check whether the random numbers of a shard chose its tokens (RFC-0006 §2.2). On the GB10, vLLM wrote the same 132 programs with `Qwen2.5-1.5B-Instruct` in four precisions. The table compares the logits of the 16,900 chosen tokens with those of the scorer:

| Written in | Largest difference | More than 0.3 | Tokens per second |
| :--- | ---: | ---: | ---: |
| `bfloat16` | 8.1 | 165 tokens | 4,545 |
| `float16` | 0.26 | 0 | 4,504 |
| `float32` with TF32 | 0.15 | 0 | 2,454 |
| `float32` | 0.15 | 0 | 1,191 |

The large differences in `bfloat16` are not evenly spread. For some shapes of a matrix, the library of the GPU adds up a product in parts and rounds in between, which makes it 2.3 times as inexact. Whether it does depends on how many texts are written at once. Most texts do not mind, but one of the 132 came out as if another model had written a part of it, in the same way each time. With this one text, the evidence against an honest shard rose to 9.1, and the limit is 14.5.

**Runtimes write text in `float16`.** It has three digits more for the same memory and time, on the GB10 as well as on the M4, where `float32` would take 2.6 times as long. Weights in `bfloat16` fit into it almost without loss. Its weakness is that nothing above 65,504 fits. The largest number that nine models with 0.5B to 8B parameters computed was 27,000, so this is rare, but it can happen. What is computed from such a number is not a number, and neither are the logits then. The backends look for that at every token, and write the shard again in `float32`, which takes up to twice the memory.

Since honest scores now almost coincide, RFC-0006 §3 can ask for more: two scores agree if they differ by at most **0.05, or 1 %**. Before, it was 1, or 5 %, which was too generous. Somebody who ran nothing and claimed the same score for every completion was right about 55 % of the texts at temperature 0.8, and 84 % at temperature 0. Now it is 7 % and 12 %, and every completion of a shard has to agree.

### 4.1 Several Texts at Once

A GPU has little to do while it reads one short text. The backends therefore read several together, up to 1,024 tokens with their prompts. Shorter texts are filled up at the end. No token looks at later ones, so this does not change what the model computes for the others. A text that is longer than that is read alone, 1,024 tokens at a time.

More is not better. In `float32`, the largest matrix products of a 14B model take twice as long for each token if 2,048 are read at once. The driver decides which texts belong together, so all runtimes do the same.

Scores computed alone and together differ by at most 0.0002, on the GB10 as well as on the M4.

---

## 5. Measurements

Every row compares the two machines, with what RFC-0006 calls the evidence against a shard. It has to exceed 14.5 to refute one. The rows are about the first number of each score, because RFC-0006 §2.2 added the second one later. RFC-0006 §5 compares both.

| Text | Named model | Completions | Largest difference | Evidence, both machines |
| :--- | :--- | ---: | ---: | ---: |
| Written by vLLM | `Qwen2.5-0.5B` | 132 | 0.0001 | -2.0 |
| Written by MLX | `Qwen2.5-0.5B` | 132 | 0.0001 | 1.0 |
| Written by vLLM | `Qwen2.5-1.5B` | 132 | 0.0003 | -1.4 |
| Written by vLLM | `Qwen3-0.6B` | 32 | 0.0001 | -0.6 |
| Written by MLX | `Qwen3-4B` | 32 | 0.0001 | 0.1 |
| Written by vLLM, greedy | `Qwen2.5-0.5B` | 32 | 0.0002 | 2.9 |
| Written by vLLM, up to 3,000 tokens | `Llama-3.2-1B` | 32 | 0.0005 | -1.0 |
| Written at temperature 1.0 instead of 0.8 | `Qwen2.5-0.5B` | 32 | 0.0001 | 79 |
| Written by `Llama-3.2-1B` | `Qwen2.5-0.5B` | 32 | 0.0001 | 711 |
| Written at temperature 1.0, up to 3,000 tokens | `Qwen2.5-0.5B` | 32 | 0.0018 | 6,618 |

Both runtimes contain version 0.23.3 of `tokenizers`, and both machines split every text into the same number of tokens. A job with one worker on each machine also went through a real broker: each wrote a shard, the other scored it first, and both shards were verified.

**Reruns.** Two runs on the same GB10 wrote 132 of 132 identical texts at temperature 0.8. Exact comparison therefore works for CUDA as well, between equal machines. This took some care: one process, random numbers that belong to a completion and not to the order of the work, and no automatic choice of kernels at start-up. Between CUDA and MLX it does not. Both use the same random numbers (RFC-0003 §4), so most short texts are the same, but a long one meets a number close to the end of a range sooner or later. Of 132 texts each by `Qwen2.5-0.5B`, both machines wrote the same 128 answers with yes or no, 76 solutions, 28 programs, and 4 poems.

Equal machines also need equal memory. If vLLM runs out of it, it puts texts aside and computes them again later, not quite in the same way. With a small cache, it did so 87 times for 132 songs at temperature 1.3, and only 12 came out the same. Audits by likelihood do not mind: the evidence was -3.8 with and without.

**Time.** The GB10 wrote 132 solutions with up to 256 tokens each at temperature 0.8, about 33,000 tokens in total, and scored them. These are the seconds it took:

| Model | Start vLLM | Write | Load the model to score | Score | Score / write |
| :--- | ---: | ---: | ---: | ---: | ---: |
| `Qwen2.5-0.5B` | 33 | 4.7 | 2 | 9.7 | 2.1 |
| `Qwen2.5-1.5B` | 29 | 8.1 | 3 | 25 | 3.0 |
| `Qwen3-4B` | 31 | 19 | 6 | 44 | 2.4 |
| `Qwen2.5-7B` | 33 | 25 | 10 | 71 | 2.9 |
| `Qwen2.5-14B` | 40 | 47 | 23 | 150 | 3.2 |

Scoring a completion takes two to three times as long as writing it, which is where the price in RFC-0006 §3.2 comes from. The GPU multiplies large matrices in `float32` five to seven times as slowly as in `float16`. Reading a text at once makes up for some of this, compared with writing it token by token. On the M4, the difference is smaller: it wrote 32 solutions with `Qwen3-4B` in 50 seconds and scored them in 63.

A writer also has to start vLLM, so a scorer earns about as much per hour in a large shard. The 7B model wrote 528 completions in 88 seconds, 121 with the start. To score 128 of them takes 79 seconds with loading, 65 % of that time, and pays 73 % of the price.

Before, files were mapped into memory while a model was loaded, and `transformers` took 100 seconds for the 7B model and 180 for the one with 14B. It now reads them instead. Texts were also scored one by one, which took 92 seconds instead of 71 for these solutions, and 65 instead of 22 for 132 answers with yes or no.

---

## 6. What Has Not Been Tested

- **Other NVIDIA hardware.** The GB10 has an Arm processor and shares its memory with the GPU. The image covers x86-64 under the same digest, but nobody has run it there.
- **Other designs.** The driver only scores Llama, Qwen2, and Qwen3 models with ordinary or Llama 3 positions, because those were compared (§5). Engines do not always read a configuration alike. For models with LongRoPE, such as Phi-4-mini, MLX uses the factors for long texts, `transformers` those for short ones, and an honest text would look foreign. Audits of other designs end without a score, so their shards are accepted as unaudited. Any design can be used with `rerun`.
- **Other tokenizers.** All of these models have tokenizers that work on bytes. Llama 2 and its relatives use SentencePiece. The driver handles both, but no such model was compared.
- **Larger models on two machines.** Models of 7B and 14B parameters only ran on the GB10, where their honest shards pass (RFC-0006 §5). The largest one whose scores were compared with those of the M4 has 4B.
- **Quantized weights across hardware.** Those made for MLX do not load in vLLM, and the other way around. A job for both has to name the original weights.
- **More than one GPU.**

---

## 7. What This Does Not Prevent

**A model made to be read in two ways.** Workers only accept one set of weights per repository, so that no two engines pick different ones. A requester could still publish a configuration with a setting that one engine obeys and another ignores. An honest text would then be refuted, and its writer would lose the pay and get a case (RFC-0002 §5.3). The requester gains nothing, still pays the scorers, and is known to the Guild, whose operator can reinstate the worker.

---

## 8. Open Questions

1. **Batches:** vLLM writes many texts at once, but texts are scored one after the other. For large shards, scoring will take several times as long as writing and pays half (RFC-0006 §7, question 4). In `float32`, padding should not change a score. Is that so on both machines? *Answered by §4.1: yes. Reading several short texts at once helps, but scoring still takes longer than writing (§5). RFC-0006 §3 therefore only scores a sample of a large shard, and pays more for it.*
2. **Rootless containers:** Does Podman offer the restrictions of §3, the GPU included, to a user without root?
3. **Start-up:** Most of a short shard's time goes into starting vLLM. A runtime that stays up between shards of one job would save it, but a compromised one could then influence later shards.
4. **Blame:** Should a writer get a case if every scorer used another runtime? The disagreement may lie between the runtimes.
