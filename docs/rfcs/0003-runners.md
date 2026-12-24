# RFC-0003: Runner Isolation and the MLX Runtime

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0001](0001-protocol.md) §2, §5. Answers open question 4 of [RFC-0002](0002-single-guild-broker.md).
- **Amended by:** [RFC-0004](0004-verifiers.md) (labels in the output, metrics), [RFC-0006](0006-likelihood-audits.md) (scoring the text of another worker, tokens in the output), [RFC-0007](0007-cuda-runtime.md) (one driver for all runtimes, CUDA)
- **Scope:** How a worker turns a lease into output on Apple Silicon without trusting the model, the dataset, or the broker

---

## 1. Problem Statement

RFC-0002 lets a worker lease a shard but leaves running it to a "digest-pinned runtime". On Linux that can be a container image. On macOS it cannot: Metal is not reachable from Linux containers, so a runtime there is a set of packages running as the volunteer's own user. Three questions follow:

1. What does the digest of such a runtime cover?
2. What may the runtime touch while it runs?
3. Who fetches the model and the dataset, and what is checked?

### 1.1 Threats

The operator trusts `hearthd` and the runtimes they put on their list. They do not have to trust anything a job names:

- A **model repository** can ship Python files, pickled weights, and configuration that asks for either to be loaded. `mlx-lm` and `transformers` both support this behind a flag.
- A **model or tokenizer file** can exploit a bug in a parser.
- A **prompt** can make the model write anything, but model output is never executed.

---

## 2. Division of Labor

`hearthd` does everything that needs the network or the credit protocol. The runtime only computes.

```text
 broker <--> hearthd --- fetches and checks ---> model files, dataset
                |                                       |
                | prompts on stdin                      | read-only
                v                                       v
            [ sandbox: Python + mlx-lm, no network, no files to write ]
                |
                | completions on stdout
                v
             hearthd --- checks and re-encodes ---> shard output, receipt
```

1. The runtime gets the prompts of its shard on standard input, not the dataset file.
2. It returns completions on standard output. `hearthd` parses them, checks that every expected completion is there exactly once, and writes the shard output itself. Bytes from the runtime never reach an artifact unchecked.
3. The runtime is one process per shard. Ending the lease kills it, and it stops by itself if `hearthd` is gone. It cannot leave children behind, because it cannot start any.

---

## 3. Inputs

### 3.1 Models

1. `model_uri` names a Hugging Face repository (`hf://<owner>/<name>`) and `model_revision` a full commit hash. A branch or tag can move, so validation now rejects it.
2. Only these files are fetched, from the top level of the repository: `*.safetensors`, `*.json`, `*.txt`, `*.model`, and `*.jinja`. Python files and pickled weights are never downloaded, so no flag or configuration can load them.
3. The weights have to be one set: `model.safetensors`, or all of `model-00001-of-0000N.safetensors` and so on. Runtimes choose differently between two sets, and would then judge each other's text by other weights. Weights with other names are not fetched.
4. Every size is checked, and the SHA-256 of every file that the hub stores by digest, which includes the weights.
5. A model larger than the memory that the worker offers is refused before the download starts.
6. A model becomes visible under its final name only after all checks pass.

The commit hash is not verified independently: the worker trusts the hub to say which files belong to a commit. An auditor who fetched different files would disagree with the result.

### 3.2 Datasets

A dataset is one JSON Lines file, `hf://datasets/<owner>/<name>@<commit>/<path>`, and must match `dataset_sha256`. Its number of lines must equal `dataset_items`.

---

## 4. Generation Parameters

`rl.rollout`, `data.synth`, and `eval.shard` all generate text, and share these `[workload.params]`. Unknown or invalid values make the manifest invalid, so mistakes surface at submission and not on a volunteer's machine.

| Parameter | Default | Meaning |
| :--- | :--- | :--- |
| `prompt_field` | `"prompt"` | Field of a dataset item that holds the user message |
| `rollouts_per_prompt` | `1` | Completions per item, 1 to 256 |
| `max_tokens` | `512` | Longest completion, 1 to 32768 |
| `temperature` | `0.0` | `0` picks the most likely token; at most `2` |
| `seed` | `0` | Changes the random numbers of the job |

A model's chat template is applied to each prompt. Templates that ask for today's date get a fixed one instead; otherwise an audit after midnight would see a different prompt.

**Random numbers.** At temperatures above 0, one random number chooses each token, and the job determines all of them. This is what audits compare (RFC-0006 §2.2), so every runtime does it in the same way:

1. The seed of a shard is the first 8 bytes, in big-endian order, of a SHA-256 over the ID of the job, its `seed`, and the first item of the shard. The job is part of it because most jobs keep the default seed, and texts for one job must not fit another.
2. The random numbers of a completion come from Python's `random.Random("<shard seed> <place>")`, where `place` counts the completions of the shard from 0. Python hashes a string. Whole numbers would not do, because it gives the same sequence to some pairs of them.
3. For each token, one call of `random()` is rounded to a multiple of `2^-24`: `(int(random() * 2**24) + 1) / 2**24`.
4. The runtime divides the logits by the temperature, turns them into probabilities, gives those of all tokens that end a text to the first of them, and adds them up in the order of the vocabulary. The first token with which the sum reaches the number, times the sum of all, is the next one.
5. Tokens with a probability of `1e-9` or less are passed over. In `float32`, a sum of 150,000 numbers is not exact enough for them. On a GPU, it can even go down from one token to the next, and some would come up a hundred times too often.

The output has one JSON object per line, ordered by item and then rollout:

```json
{"item":0,"rollout":0,"text":"...","finish_reason":"stop"}
```

A line also has the IDs of its `tokens` if the text does not tell which ones the model chose (RFC-0006 §2.1):

```json
{"item":0,"rollout":1,"text":"...","tokens":[1249,235,236],"finish_reason":"stop"}
```

---

## 5. The MLX Runtime

### 5.1 What the Digest Covers

A runtime reference such as `hearth/mlx-lm@sha256:…` is the SHA-256 of a **runtime definition**:

1. the exact Python version,
2. a lockfile with the version and SHA-256 of every package,
3. the driver that reads prompts and writes completions, and the backend that runs the model for it ([RFC-0007](0007-cuda-runtime.md) §2).

The definition is part of the `hearthd` source, so it is reviewed like any other code, and changing any part changes the reference. `hearthd runtime install` builds the environment from it. Only prebuilt packages are accepted, so installing runs no package code.

The digest describes what an honest worker runs. It cannot prove what a dishonest one ran; audits are for that. The sandbox profile is not part of the digest, because it protects the worker and does not affect the output.

### 5.2 Sandbox

The runtime runs under `sandbox-exec` with a profile that denies everything and then allows:

| Allowed | Why |
| :--- | :--- |
| Read the runtime and the model | To run |
| Open the GPU and shared surfaces, reach the Metal compiler | MLX compiles kernels as it runs |
| Read and write a private shader cache | The Metal compiler insists on one |
| What Apple's `system.sb` allows, minus other processes, bundled XPC services, and the system log | Any process needs it to start |

It has no network, cannot start processes, cannot read the home directory, and cannot write anywhere else. The environment is empty except for what the runtime needs.

Two details were not obvious:

- `system.sb` lets a process read the arguments **and environment variables** of the user's other processes through `sysctl`. Those often hold access tokens. Closing this takes two rules, one for `sysctl` and one for `process-info`, and the second must not be limited to `(target others)`, which leaves out processes in the same group.
- The Metal compiler writes to a cache shared by all of the user's applications. Allowing that would let a compromised runtime plant shaders for other programs. `hearthd` gives each run its own cache directory and deletes it afterwards.

Apple marks `sandbox-exec` as deprecated without offering a replacement for command-line programs. If a macOS release removes it, the runner must refuse to start; it never falls back to running without a sandbox.

### 5.3 Reproducibility

On one machine (Apple M4, macOS 27.3) repeated runs gave identical bytes, greedy and sampled, inside and outside the sandbox. That is not evidence for other machines: MLX ships different binaries for different macOS releases, and GPU generations may round differently.

With exact comparison, an honest worker on different hardware could therefore lose a tie-break. Audits by likelihood ([RFC-0006](0006-likelihood-audits.md)) avoid that. With exact comparison, a Guild should only audit MLX jobs between machines with the same chip and macOS release.

---

## 6. Open Questions

1. **Across Apple chips:** Do M1 to M4 and macOS 15 to 27 produce the same bytes? If not, should exact comparison also require the same chip and system?
2. **Metrics:** `tolerance` compares a metric, and only a verifier can compute one. Which verifiers come first, and do they run in the worker, the broker, or both? *Answered by [RFC-0004](0004-verifiers.md).*
3. **GPU limits:** macOS offers no way to cap a process's GPU memory or time. Is killing it at the end of the lease enough?
4. **Linux:** An OCI runtime needs the same guarantees (no network, read-only inputs, no children left behind). Which container engines can `hearthd` rely on? *Answered by [RFC-0007](0007-cuda-runtime.md): Docker, so far.*
