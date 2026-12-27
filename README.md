# Hearth

> **Compute shouldn't require a billion-dollar datacenter.**  
> A federated, non-token compute commons for grassroots AI research — built in Rust.

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Status: RFC / Prototype](https://img.shields.io/badge/Status-RFC_%26_MVP-orange.svg)](docs/rfcs/0001-protocol.md)
[![Tokens: None](https://img.shields.io/badge/Tokens-None_%28Mutual_Credit%29-black.svg)](#why-no-tokens)
[![Rust: Edition 2024](https://img.shields.io/badge/Rust-Edition_2024-DEA584.svg)](Cargo.toml)

---

## Manifesto

Modern AI research is rapidly consolidating behind a handful of hyper-capitalized labs. When frontier compute exists only inside private mega-clusters, independent researchers, small university labs, and open-source builders are reduced to API tenants.

**Hearth** is an open protocol and single-binary Rust runtime for pooling idle consumer and lab GPUs across the internet—without crypto speculation, without anonymous abuse, and without fighting hyperscalers on their own terms.

Instead of attempting fragile, tightly-coupled 1T-parameter synchronous pretraining over residential broadband, Hearth targets **loosely-coupled, asynchronous, and verifiable workloads** where heterogeneous hardware (RTX rigs, Apple Silicon, spare university nodes) actually shines.

### Core Principles

1. **Open Artifacts Only** — Every job executed on Hearth must publish its outputs (weights, datasets, trajectories, eval logs) under an OSI/open-data license. No secret proprietary runs.
2. **Identity & Federation, Not Anonymity** — Nodes belong to accountable Guilds (labs, OSS collectives, research circles) backed by verifiable handles (GitHub, ORCID, Ed25519 keys). Guilds federate on trust, never blind anonymity.
3. **No Tokens. Pure Mutual Credit.** — Warm the hearth when your machine is idle; draw compute when you run an experiment. Credits are non-transferable, non-monetary, and decay over time to prevent hoarding.
4. **Async & Verifiable by Design** — Built for high-latency, churn-tolerant, mixed-hardware tasks: RL rollouts, synthetic data pipelines, sharded evaluations, and low-communication local-step training.
5. **Zero Arbitrary Code Execution** — Workers never execute untrusted Python scripts. A hardened Rust daemon orchestrates audited, digest-pinned ML runtimes (`vllm`, `mlx-lm`, `pytorch-local-step`) parameterized strictly by declarative TOML manifests.

---

## Status

Hearth is a protocol draft with a working prototype. [Try two Guilds](docs/two-guilds.md) on one machine without a GPU, or share work with an operator you know. **Keep the brokers on loopback or a private network with trusted peers.** We have tried text generation with small models on Apple silicon and NVIDIA GPUs.

The table lists what works today. The design below also covers planned features.

| Area | State |
| :--- | :--- |
| Manifest validation | Implemented |
| [Member terminal](docs/terminal.md) ([RFC-0012](docs/rfcs/0012-terminal-and-agents.md)) | `hearth tui` shows your jobs, publication duties, balance and pending proposals. Review a sealed home-only job before submitting. `status --json`, `balance --json` and `watch --jsonl` expose owner observations. |
| [Tools for isolated readers](docs/terminal.md#give-a-tool-a-limited-view) | `hearth handoff` exports a limited snapshot, proposal or decision. `hearth agent --json` and `hearth mcp` also support a revocable live view of one job for a separate local user on macOS or Linux. These interfaces expose no submission operation. |
| Native Mac app, [invitations](docs/rfcs/0009-membership-and-invitations.md), [machine listings](docs/rfcs/0010-machine-availability.md) and [named writers](docs/rfcs/0011-scoped-assignments.md) | Proposed. The terminal demo simulates writer selection and worker controls. |
| NCU ledger: decay, overdraft, escrow locking and forfeiture | Implemented, in memory |
| Settlement rules for signed receipts, fixed quotes, peering limits and audits | The simulation adjusts trust scores in memory. Brokers record cases in SQLite. |
| End-to-end job flow | Try the [simulation](#quickstart) or run `scripts/smoke.sh` for a job through the broker and workers. |
| Publication check before escrow settles ([RFC-0005](docs/rfcs/0005-publication-checks.md)) | Implemented for Hugging Face and GitHub: public without an account, on the default branch, promised license, same SHA-256. An operator confirms Zenodo records by hand. Nothing checks later whether an artifact is still public |
| NCU benchmark | Not implemented; requesters set the price per shard |
| Single-Guild broker ([RFC-0002](docs/rfcs/0002-single-guild-broker.md)): HTTP API, SQLite, leases, audits, escrow | Implemented in `hearthd broker` |
| Worker daemon: leases, renewal, signed receipts, shutdown | Implemented in `hearthd worker` |
| `mlx-lm` runner ([RFC-0003](docs/rfcs/0003-runners.md)): pinned runtime, checked inputs, sandbox | Implemented for `rl.rollout`, `data.synth`, and `eval.shard`; same-machine results are reproducible, results across chips are untested |
| `vllm` runner ([RFC-0007](docs/rfcs/0007-cuda-runtime.md)): pinned image, container without a network | Implemented for the same primitives with Docker on Linux; tested on an NVIDIA GB10 with models of up to 14B parameters, but not on x86-64 |
| Verifiers ([RFC-0004](docs/rfcs/0004-verifiers.md)): workers label completions, the broker repeats the check for every shard | Implemented for numeric answers |
| Audits by likelihood ([RFC-0006](docs/rfcs/0006-likelihood-audits.md)): two workers compute how likely the model is to write a text, instead of writing it again. They look at up to 128 completions of a shard, which the broker draws after the text is handed in | Implemented for `mlx-lm` and `vllm`, which can audit each other, and for Llama, Qwen2, and Qwen3 models. The job's random numbers choose every token, so audits find text that another model, another temperature, or a script produced, copies from anywhere (another prompt, shard, or job, or a dataset), and texts that end too early. Does not find copies of answers that the model is almost certain of, a few cheap texts among many honest ones (an audit often misses 1 % of a large shard), single words that the model almost chose, or nearly identical weights |
| Work between Guilds ([RFC-0008](docs/rfcs/0008-work-between-guilds.md)) | Two brokers can share work. Operators choose a credit limit and kinds of work per peer. One Guild audits results and signs an account. The other checks the publication. `hearthd peer sync` checks the account and pays workers once. Operators can [recheck a refuted text or score](docs/two-guilds.md#check-a-verdict-from-circle) with `hearthd peer check`. |
| `train.local_step`, verifiers for code and symbolic math | Not implemented |

---

## Architecture

Hearth avoids both a central corporate choke point and the chaos of an anonymous swarm. It combines a **federated guild topology** (inspired by Mastodon/Matrix), **tit-for-tat reciprocity** (inspired by BitTorrent), and **asynchronous sharding** (inspired by BOINC).

```text
                +-------------------------+           +-------------------------+
                |    Guild A (OSS Lab)    |<=========>|   Guild B (Uni Circle)  |
                |  - Identity Registry    | Federation|  - Identity Registry    |
                |  - Mutual Credit Ledger | (Peering) |  - Mutual Credit Ledger |
                |  - Async Shard Broker   |           |  - Async Shard Broker   |
                +------------+------------+           +------------+------------+
                             |                                     |
          +------------------+------------------+                  +------------------+
          |                  |                  |                                     |
   +------+------+    +------+------+    +------+------+                       +------+------+
   | hearthd(rs) |    | hearthd(rs) |    | hearthd(rs) |                       | hearthd(rs) |
   | 2x RTX 4090 |    | M4 Max Mac  |    |  Lab A100   |                       |  RTX 5090   |
   | [vllm oci]  |    | [mlx runner]|    | [vllm oci]  |                       | [vllm oci]  |
   +-------------+    +-------------+    +-------------+                       +-------------+
```

### Why Rust for the Control Plane?

Asking individual researchers to install a fragile Python virtualenv just to donate overnight GPU cycles kills adoption and weakens isolation. Hearth splits cleanly along the trust boundary:

* **Rust (`hearth` / `hearthd`)** — Single static binary for macOS (Apple Silicon) and Linux. Owns protocol invariants, Ed25519 signing, mutual credit ledgers, federation peering, WASM verifier sandboxes, and shard orchestration.
* **Isolated ML Runners** — Digest-pinned OCI containers or sandboxed local adapters (`vllm`, `mlx-lm`, `pytorch`) invoked strictly as data-in / artifact-out workers with outbound networking disabled.

### Lifecycle of an Async Job

1. **Declare** — A researcher submits a signed `.hearth.toml` manifest referencing content-addressed public inputs (model revision + dataset SHA-256) and a public output repository.
2. **Escrow** — The requester's Guild locks mutual credits in an **Openness Escrow**.
3. **Shard & Dispatch** — The broker slices the job into small, idempotent shards (typically 5–15 minutes each) and routes them across local workers and peered Guilds.
4. **Execute Safely** — Rust worker daemons run shards inside a pinned, network-isolated ML runtime with read-only weights.
5. **Verify** — Completed shards are checked by deterministic verifiers (e.g., unit tests, symbolic math equivalence) or probabilistic peer spot-checks.
6. **Publish & Settle** — Once the final open artifact is published and its hash matches the manifest, the Openness Escrow settles and Guild ledgers update.

---

## Supported Workload Primitives

Hearth intentionally narrows its scope to four **loosely-coupled, high-leverage primitives**:

| Primitive | Ideal Use Cases | Network Overhead | Verification Model |
| :--- | :--- | :--- | :--- |
| **`rl.rollout`** | Math/code reasoning trajectories, RLVR, tree search | Very Low | Deterministic verifier (tests, SymPy/Lean) |
| **`data.synth`** | Distillation, dataset curation, LLM-as-a-Judge | Low | Peer spot-check: same output, or likelihood of the text |
| **`eval.shard`** | Large benchmark suites, safety/red-team sweeps | Very Low | Peer spot-check: same output, or likelihood of the text |
| **`train.local_step`** | DiLoCo / DisTrO local SGD + compressed pseudo-gradients | Medium | Norm-bound filtering + audit checkpoints |

---

## Why No Tokens?

Tokenized compute networks (DePIN) systematically drift from research utility toward financial speculation:

* **Capital recapture:** Liquid compute tokens attract industrialized GPU farms with subsidized power, crowding out individual researchers and recreating the centralization we set out to counter.
* **Adversarial noise:** Financial rewards incentivize sybil farming, forged compute receipts, and reward hacking.

Hearth uses **Non-Transferable Mutual Credit (NCU — Normalized Compute Units)**:

* Earn `NCU` by completing verified shards (normalized across hardware via a standard micro-benchmark).
* Your effective balance sets your queue priority across local and peered Guilds (BitTorrent-style *tit-for-tat*).
* Unused credits decay with a configurable half-life (default: 30 days) so no single actor can hoard permanent priority over the commons.

---

## Declarative Job Manifest

Workers never execute arbitrary user scripts. Every run is specified as a static, verifiable manifest (see [`examples/gsm-hard-rlvr.hearth.toml`](examples/gsm-hard-rlvr.hearth.toml)):

```toml
# Declarative manifest for a verifiable RL rollout experiment.
api_version = "hearth/v1alpha1"
kind = "AsyncJob"

[metadata]
name = "gsm-hard-rlvr-sweep-04"
author = "github:sodeyama"
guild = "guild.tokyo-oss-lab.example"
license = "Apache-2.0"

[artifact]
# Open Artifacts Mandate: results must be published here before escrow settles.
publish_target = "hf://datasets/sodeyama/gsm-hard-rollouts-04"
publication_deadline_hours = 72

[workload]
primitive = "rl.rollout"
runtimes = [
  "hearth/vllm@sha256:dd0baea4be9285c5b64bb52b24c2789235b67f1fddc9c3c0e6237ede9a0bdc45",
  "hearth/mlx-lm@sha256:6a96c41b3b5710bf8b1ebb7f9cdb8d6143526834731ade92c473d61aacc10837",
]
model_uri = "hf://Qwen/Qwen2.5-7B-Instruct"
model_revision = "a09a35458c702b33eeacc393d103063234e8bc28"
dataset_uri = "hf://datasets/reasoning-machines/gsm-hard@960448f73503112d4226baeb8eb41d3fb5ae2506/gsmhardv2.jsonl"
dataset_sha256 = "2032b0188a49ac0ec38cbe1e695e7d62d6dddc44bbb64f920728aca710e9ddef"
dataset_items = 1319
verifier = { name = "hearth.verifiers.numeric_answer_v1", answer_field = "target" }

[workload.params]
prompt_field = "input"
rollouts_per_prompt = 16
temperature = 0.8
max_tokens = 2048

[scheduling]
shard_size = 33
min_vram_gb = 24
ncu_per_shard = 0.2
spot_check_rate = 0.05
# CUDA and MLX never write the same text, so an auditor computes how likely the
# model is to write it, instead of repeating the work (RFC-0006).
audit = "likelihood"
```

---

## Quickstart

Requires **Rust 1.88+** (Edition 2024). The test suite also needs **Python 3.10+**.

Try the [terminal](docs/terminal.md) without a key, GPU or running Guild.
Select a writer with **Space** and press **Enter** to inspect a simulated
proposal. Press **?** for keys or **q** to leave.

```sh
cargo run --locked --bin hearth -- tui --demo idle
```

```bash
# Validate a Hearth AsyncJob manifest against all protocol invariants
cargo run --bin hearth -- validate examples/gsm-hard-rlvr.hearth.toml

# Run an end-to-end simulation of federated guilds, decaying mutual credit,
# peer spot-check slashing, and Openness Escrow settlement
cargo run --bin hearth -- simulate examples/gsm-hard-rlvr.hearth.toml

# Run the workspace test suite
cargo test --workspace

# Run a complete job through a real broker and two workers on this machine
scripts/smoke.sh
```

### Run a Guild

The `dry-run` runner writes placeholder output, which is enough to try the whole protocol on any machine: leases, audits, credit, and escrow. The commands below use `hearth` and `hearthd` from `cargo build`, in `target/debug/`.

**The operator** starts the broker and vouches for members by their public key. An audit needs someone other than the worker who ran the shard, so a Guild needs at least two workers besides the requester, and three to find out who is wrong.

```bash
hearthd broker --config examples/guild.toml
hearthd member add --config examples/guild.toml github:alice <public key>
```

**Every member** creates a key and sends the operator the public key it prints. The key file is the member's identity in the Guild, so keep it private.

```bash
hearth keygen --handle github:alice --guild guild.tokyo-oss-lab.example --out alice.key
```

**A worker** lists the runtimes it is willing to start in a copy of [`examples/worker.toml`](examples/worker.toml). It only makes outbound requests, so it can sit behind NAT.

```bash
hearthd worker --config worker.toml
```

**On a Mac with Apple silicon**, a worker can run real models. Start from [`examples/worker-mlx.toml`](examples/worker-mlx.toml) and install the runtime once, which needs [`uv`](https://docs.astral.sh/uv/) and about 550 MB.

**On Linux with an NVIDIA GPU**, start from [`examples/worker-cuda.toml`](examples/worker-cuda.toml). This needs Docker with the [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html), and 40 GB of disk space for the image. Whoever may use Docker can become root on the machine, so give the worker a user of its own.

```bash
hearthd runtime list                          # the references of this build
hearthd runtime install --config worker.toml
```

[`examples/gsm-hard-small.hearth.toml`](examples/gsm-hard-small.hearth.toml) is a job for both, in which they audit each other. The Guild has to list their references in `approved_runtimes`, as the example does. `scripts/smoke.sh --gpu` does all of this in a temporary Guild on one machine.

**A requester** submits a manifest, such as [`examples/dry-run.hearth.toml`](examples/dry-run.hearth.toml) with their own handle as `author`, then publishes the result. The repository has to be public and carry the license from the manifest: in the metadata of its card on Hugging Face, or as a license file on GitHub.

The broker assembles the artifact after the job closes. Wait for `hearth status` to show the artifact digest before running `hearth fetch`.

```bash
export HEARTH_BROKER=http://127.0.0.1:7717 HEARTH_IDENTITY=alice.key
hearth submit job.hearth.toml
hearth status <job>
hearth fetch <job> --out artifact.jsonl
hearth publish <job> --file artifact.jsonl --revision <commit>
```

The broker then looks at the repository itself, and the escrow settles if everything is as promised. Otherwise `hearth status` says what is wrong, and a new report can be sent until the deadline. The operator decides what the broker cannot check:

```bash
hearthd publication list --config examples/guild.toml
hearthd publication confirm --config examples/guild.toml <job>   # or reject
```

When your own broker rules against a member, it logs a warning. The Guild audits every result from that member until the operator reviews the case. A verdict from another Guild does not open a case at home.

```bash
hearthd member list --config examples/guild.toml
hearthd member cases --config examples/guild.toml github:bob
hearthd member reinstate --config examples/guild.toml github:bob
```

**Two Guilds.** Follow the [two-Guild guide](docs/two-guilds.md) to run both sides locally or share work with a Guild you know. Use the same version on both sides. Tell members first that the other Guild learns handles and public keys.

For a quick local test, two brokers exchange jobs, results and signed accounts over loopback. A worker talks only to its own broker. The [relay tests](crates/hearth-daemon/tests/relay_http_tests.rs) check writing, scoring and payment. The [publication tests](crates/hearth-daemon/tests/peer_publication_tests.rs) use a local file host. The [verdict tests](crates/hearth-daemon/tests/peer_check_tests.rs) repeat a decision from saved records. These tests need no GPU or model download.

```bash
cargo test --locked -p hearth-daemon --test relay_http_tests --test peer_config_tests --test peer_publication_tests --test peer_check_tests
```

To borrow work, set `broker` and `credit_limit_ncu` in the other Guild's entry in [guild.toml](examples/guild.toml). Omitting the limit keeps borrowing off in `hearthd`. Zero permits only repayment. Set `primitives` to restrict new work in both directions. Restart the broker after editing the file.

The broker checks for local work first. It then starts with the peer it owes the most after counting work in hand. It checks the job and any expected answers before asking for a lease. A successful receipt at home means the result is saved. The broker retries interrupted transfers after a restart. The other Guild still has to judge the work. Run `peer sync` to collect the payment.

A worker poll spends up to 40 seconds visiting peers. Each gets a share of the time left. The broker checks up to 16 jobs at a time. A manifest and its expected answers must fit in 64 MiB. The broker skips a larger job before downloading the dataset.

The working broker compares each published shard with the first signed list of verified outputs. It checks for every paid text, even when payment arrives later. Run `hearthd peer publications` to see what is pending or needs a decision. An open publication case stops new borrowing from that Guild.

For a configured peer, run these commands on each broker host. Use the other Guild's domain. Set `broker` to its URL for `jobs` and `sync`.

```bash
hearthd peer key --config examples/guild.toml
hearthd peer jobs --config examples/guild.toml guild.uni-circle.example
hearthd peer sync --config examples/guild.toml guild.uni-circle.example
hearthd peer list --config examples/guild.toml
hearthd peer account --config examples/guild.toml guild.uni-circle.example > account.jsonl
```

- Run `peer sync` to read the other Guild's account until no new entry arrives. A visit has a five-minute deadline and accepts up to 64 MiB of account replies. A page already being saved can finish. If either limit or a lost connection interrupts it, run it again. It resumes after the last saved page. Each page, including the payments at local quotes, commits in one transaction. The broker keeps even entries it cannot match to a delivery. They pay nobody.
- `peer account` reads the saved copy offline, even if the broker key is lost. The first line holds the public key and the latest signed account with an empty list of entries. Each following line is one entry, in order. Put those entries back in the list to verify the account. Check the key against the one exchanged with the operator.
- In `peer list`, `owed` is what this Guild has ever promised the peer. `promised_by_peer` is what the peer signed. `earned` shows how much each member has earned from that peer before decay. None of these figures falls when the other Guild does work in return.
- `held` and `delivered` count local quotes, including deliveries the peer never acknowledges. An unused lease frees room when it expires or goes back. A signed 4xx refusal of the receipt ends the wait for a verdict. The delivery still counts. Only an operator can forgive a loss. For example, `hearthd peer write-off --config examples/guild.toml guild.uni-circle.example 1.5` writes off 1.5 NCU if that much delivered work remains after our own debt and earlier write-offs. It changes neither account nor any member balance.
- `max_open_shards` limits how much work one peer can hold. It defaults to 16 and includes results waiting for a verdict. To end a peering, set `closing = true` and restart. The peer may still read shared jobs. Finish existing work and sync both accounts. Wait for `open_shards`, `working`, `pending_publications` and `publication_cases` to reach zero. An absent count means zero. Confirm with the other operator that both Guilds have their final signed accounts before removing the entry.

### Workspace Layout

```text
crates/
├── hearth-core/    # Protocol types, manifest validator, NCU ledger, verifiers, federation router
├── hearth-client/  # Broker API types, request signing, HTTP clients, key files
├── hearth-daemon/  # `hearthd`: the broker of a Guild, and the worker
└── hearth-cli/     # `hearth` CLI for requesters
docs/rfcs/         # Protocol RFCs (starting with RFC-0001)
examples/          # Job manifests, and broker and worker configuration
scripts/           # Checks for contributors, and the end-to-end smoke test
```

---

## Trust, Safety & Legal Hygiene

Open P2P networks fail when they become unaccountable vectors for abuse. Hearth bakes guardrails into the protocol itself:

* **Accountable Identities:** Anonymous jobs are rejected at validation time, and only Guild-vouched members can earn, spend, or audit. Shard receipts are signed with Ed25519 and checked against the key the Guild registered.
* **Verdicts between Guilds** — The requesting broker opens a case when it refutes a peer's result. Three open cases stop new leases to that peer. The working Guild can [repeat the check](docs/two-guilds.md#check-a-verdict-from-circle). Its operator decides what to do.
* **Public Content-Addressed Inputs:** Datasets and base weights must be referenced by public URI and immutable digest. Guilds can enforce local dataset/license policies before peering.
* **Hermetic Sandboxing:** Workers execute pinned container/WASM runtimes with outbound network disabled during shard compute.

---

## Roadmap

The [first Mac invitation trial](docs/mac-invitation.md) describes the proposed
desktop experience for two groups that know each other and how to test it.
The CLI and [terminal dashboard](docs/terminal.md) share the Rust client.
The native desktop client is still planned.

* **Phase 0 — Protocol RFC & Rust Reference Core (Done)**
  * [RFC-0001](docs/rfcs/0001-protocol.md): Federated Guilds, Mutual Credit, Spot-Check Verification, and Openness Escrow
  * Cargo workspace (`hearth-core` + `hearth-cli`) implementing manifest validation, decaying NCU ledger, federation peering, and end-to-end simulation
* **Phase 1 — Real Single-Guild Daemon (`hearthd`) for CUDA & Apple Silicon (Current)**
  * [RFC-0002](docs/rfcs/0002-single-guild-broker.md): Async Tokio/Axum broker & pull-based worker daemon (done)
  * [RFC-0003](docs/rfcs/0003-runners.md): Sandboxed execution adapters for `mlx-lm` (Apple Silicon, done)
  * [RFC-0004](docs/rfcs/0004-verifiers.md): Verifier for numeric answers in `rl.rollout` (done)
  * [RFC-0005](docs/rfcs/0005-publication-checks.md): Automated Hugging Face / GitHub publication check for escrow settlement (done)
  * [RFC-0006](docs/rfcs/0006-likelihood-audits.md): Audits across hardware that find out which model wrote a text (done)
  * [RFC-0007](docs/rfcs/0007-cuda-runtime.md): Containers for `vllm` on NVIDIA GPUs, and scores that match those of a Mac (done; x86-64 to be tested)
* **Phase 2 — Guild-to-Guild Federation**
  * [RFC-0008](docs/rfcs/0008-work-between-guilds.md): Leases through the worker's own broker, audits that no peer can decide alone, signed accounts, a limit on what a Guild can owe, and local checks of a peer's verdicts (prototype)
  * Reproducible NCU micro-benchmark suite and WASM-sandboxed deterministic verifiers
* **Phase 3 — Low-Communication Distributed Training**
  * `train.local_step` adapter (DiLoCo / compressed pseudo-gradient sync) with fault-tolerant checkpointing across heterogeneous islands

---

## Contributing

Hearth is in its **RFC & foundational prototype** stage. We welcome Rust systems engineers, ML researchers, and open-science advocates who want AI research to remain accessible outside mega-corporations.

* Read [`docs/rfcs/0001-protocol.md`](docs/rfcs/0001-protocol.md)
* Check [`CONTRIBUTING.md`](CONTRIBUTING.md)
* Open an issue or PR to challenge protocol assumptions, verification math, or workload primitives.

## License

Copyright 2026 sodeyama. Licensed under the **Apache License, Version 2.0**. See [LICENSE](LICENSE) for details.  
Initiated in the open by [@sodeyama](https://github.com/sodeyama).
