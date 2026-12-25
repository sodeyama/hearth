# RFC-0001: The Hearth Protocol

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Scope:** Federated Guilds, Mutual Credit, Async Verification, Openness Escrow
- **Amended by:** [RFC-0002](0002-single-guild-broker.md) (leases, quotes, adjudication, escrow clock), [RFC-0003](0003-runners.md) (runtimes), [RFC-0004](0004-verifiers.md) (verifiers), [RFC-0005](0005-publication-checks.md) (publish targets and their check), [RFC-0006](0006-likelihood-audits.md) (audits across hardware), [RFC-0008](0008-work-between-guilds.md) (work between Guilds)

---

## 1. Problem Statement

Training and evaluating modern AI systems increasingly requires compute budgets accessible only to hyperscalers and venture-backed frontier labs. Existing attempts to pool distributed hardware face two recurring failure modes:

1. **Tightly-coupled sync over WAN fails physically.** Conventional distributed training requires step-level all-reduce synchronization designed for InfiniBand/NVLink fabrics, collapsing under residential latency, jitter, and heterogeneous GPUs.
2. **Tokenized or anonymous P2P fails socially and legally.**
   - Liquid crypto tokens attract industrialized GPU farms and sybil attackers, recentering compute around capital.
   - Anonymous execution pools invite gradient poisoning, arbitrary code exploitation, and liability from illicit or non-consensual workloads.

Hearth resolves both tensions by narrowing *what* is computed and redesigning *who* participates.

---

## 2. Design Tenets

1. **Asynchrony over Lockstep:** Workloads are decomposed into small, idempotent shards (5–15 minutes) executed independently.
2. **Federation over Anonymity:** Trust is anchored in real-world or pseudonymous-but-accountable research identities (GitHub, ORCID, institutional domains) grouped into autonomous **Guilds**.
3. **Reciprocity over Financialization:** Compute is accounted via non-transferable, time-decaying **Normalized Compute Units (NCU)**.
4. **Openness by Protocol:** Compute drawn from the commons is conditionally escrowed until the resulting artifact is published under an open license.
5. **Pinned Primitives over Arbitrary Code:** Workers only execute digest-pinned runtimes with declarative manifests.

---

## 3. Actors and Topology

### 3.1 Identity

Every participant holds an `Identity`:
- `handle`: External verifiable namespace (`github:<user>`, `orcid:<id>`, `domain:<host>/<user>`). Anonymous handles are rejected. A handle has at most 256 characters, and only ASCII letters, digits, and `-._/` after the prefix. Otherwise two handles could look the same, one could look like a member of another Guild, and a shell could act on one that an operator pastes. Two handles that differ only in upper and lower case belong to the same person, so a broker registers only one of them.
- `guild_domain`: Home Guild vouching for the participant.
- `public_key`: Ed25519 key used to sign manifests and shard receipts.

### 3.2 Guilds and Federation

A **Guild** is an independent administrative unit (e.g., a university lab, an OSS collective, or a regional group of independent researchers) running:
- An **Identity Registry** (membership & vouching policy),
- A **Mutual Credit Ledger** (per-member NCU balances & escrows), and
- An **Async Shard Broker** (job queueing, leasing, and spot-check scheduling).

Two Guilds establish a **Peering Agreement** specifying:
- `trust_score` $\in [0.0, 1.0]$: Dynamically updated based on verified shard accuracy.
- `bilateral_credit_limit`: Maximum net NCU imbalance tolerated between the two Guilds before cross-guild borrowing pauses.
- `allowed_primitives`: Subset of workload primitives the peering Guild agrees to host.

*[RFC-0008](0008-work-between-guilds.md) replaces the first two. A trust score that rises with every verified shard never stops a peer that cheats now and then, and each Guild sets its own limit.*

This creates a **blast-radius boundary**: if a rogue worker joins Guild X and submits forged shards, Guild X absorbs the reputation penalty when peered Guilds detect the discrepancy.

---

## 4. Mutual Credit & Anti-Hoarding Economics

### 4.1 Normalized Compute Units (NCU)

Heterogeneous hardware (e.g., RTX 4090, RTX 5090, Apple M4 Max, A100) cannot be accounted fairly by raw wall-clock hours. Workers periodically execute a standardized deterministic micro-benchmark for each supported runtime to determine their `ncu_per_hour` rating.

### 4.2 Exponential Decay

To prevent early contributors from hoarding indefinite queue monopoly, positive NCU balances decay exponentially with a Guild-configured half-life $T_{1/2}$ (default: 30 days):

$$B_{\text{eff}}(t) = B_0 \cdot 2^{-\frac{t - t_0}{T_{1/2}}}$$

Negative balances (short-term borrowing within a member's overdraft limit) do **not** decay—debt must be repaid through verified compute contribution.

### 4.3 Tit-for-Tat Scheduling

Job queues are ordered by a requester's effective balance $B_{\text{eff}}$ combined with fairness aging. Contributors who actively warm the hearth during idle hours experience immediate scheduling priority when they launch their own experiments.

---

## 5. Openness Escrow (Open Artifacts Mandate)

To guarantee that Hearth remains a public-good research commons rather than free private cloud infrastructure:

1. Every `AsyncJob` manifest MUST declare:
   - An approved open license (`Apache-2.0`, `MIT`, `BSD-3-Clause`, `CC-BY-4.0`, `CC0-1.0`, `ODC-By`).
   - A public `publish_target` URI (e.g., `hf://...`, `github://...`, `zenodo://...`) of at most 256 bytes. It appears in every list of jobs, like the `name` in the metadata, which is a single line of at most 200 bytes. Otherwise one member could fill the lists of everyone, including other Guilds.
   - A `publication_deadline_hours` window (bounded by Guild policy, default max 168h).
2. On job acceptance, the Guild locks `collateral = estimated_job_ncu * escrow_multiplier` in an `OpennessEscrow`.
3. Upon job completion, the requester publishes the compiled artifact and submits its public commit/revision hash.
4. Automated Guild verifiers fetch metadata from `publish_target` and verify license + content digest match.
5. **Settlement:**
   - **Verified open publication:** Collateral is unlocked and returned to the requester's ledger. Collateral drawn from a positive balance decays while locked, exactly as it would have in the ledger, so an escrow cannot be used to hoard. Collateral covered by overdraft is returned in full.
   - **Missed deadline or non-open license:** Collateral is forfeited (burned from the requester's balance), and further job submissions are suspended until resolved.

---

## 6. Workload Primitives & Verification

### 6.1 Pinned Primitives

All jobs MUST select one of four primitives and pin an immutable container/WASM digest (`@sha256:...`):

1. **`rl.rollout`**: Generates candidate trajectories for verifiable reasoning tasks (math, code, formal proofs). Verification is **deterministic**—any peer or broker can re-run the lightweight verifier (e.g., unit test suite or symbolic checker) at a fraction of inference cost.
2. **`data.synth`**: Synthetic dataset generation, distillation, or judge scoring over public prompt shards. Verified via probabilistic spot-checks and output distribution/digest checks.
3. **`eval.shard`**: Sharded benchmark evaluation with fixed RNG seeds. Verified via probabilistic spot-checks.
4. **`train.local_step`**: DiLoCo / DisTrO-style local optimization for $H$ steps followed by compressed pseudo-gradient emission. Verified via norm-bound anomaly filtering and periodic audit replays.

### 6.2 Probabilistic Spot-Check Protocol

For non-deterministic or expensive-to-recheck primitives, the broker schedules redundant execution on an independent peer with probability $p$ (default `spot_check_rate = 0.05`, configurable per job and Guild risk profile).

Given a primary receipt $R_1$ and an audit receipt $R_2$:
- **Exact match mode** (deterministic seeds / verifiable outputs): `R1.output_sha256 == R2.output_sha256`.
- **Likelihood mode** (cross-architecture floating-point variance, e.g., CUDA vs. MLX): auditors do not repeat the work but compute how likely the model named in the job is to have written $R_1$. See [RFC-0006](0006-likelihood-audits.md).

If verification fails:
1. The shard is marked `DISPUTED` and reassigned to a third tie-breaker worker.
2. The dishonest or faulty worker's NCU reward is withheld.
3. It counts against the worker ([RFC-0002](0002-single-guild-broker.md) §5.3) and against its Guild ([RFC-0008](0008-work-between-guilds.md) §5.2).

### 6.3 Settlement Rules

*These assume that somebody sees the ledgers of both Guilds. [RFC-0008](0008-work-between-guilds.md) has the rules for two brokers that do not.*

A Guild settles a shard only if all of the following hold. A receipt that fails any of them is refused without moving credit or trust.

1. The requester, the worker, and the auditor (if any) are vouched members of their Guilds, presenting the public key registered there.
2. The audit covers the same job and shard, and comes from a different participant. The same handle or key vouched by another Guild is still the same participant.
3. For cross-guild shards, a peering agreement exists, is active, and allows the primitive. The claimed NCU fits within `bilateral_credit_limit`.
4. The shard has not been settled, and this worker has not already failed verification on it.

Verification runs before the credit limit in rule 3 is applied, so a forged receipt is slashed even when its claim is too large to settle. A valid receipt refused for lack of credit may be resubmitted later.

---

## 7. Threat Model Summary

| Threat | Mitigation in Hearth |
| :--- | :--- |
| Arbitrary code execution on volunteer PCs | Declarative TOML manifests + digest-pinned hermetic runtimes; zero user script execution. |
| Sybil farming / free-riding | Non-anonymous Guild vouching + non-transferable decaying NCU + tit-for-tat queue priority. |
| Capital capture by GPU farms | Credits cannot be sold, transferred, or cashed out; decaying balances cap permanent dominance. |
| Silent data/gradient poisoning | Deterministic verifiers (`rl.rollout`), probabilistic spot-checks, norm bounds, and Guild-level trust slashing. |
| Illicit / private commercial abuse | Public content-addressed inputs + Openness Escrow enforcing public artifact release + Guild allowlists. |

---

## 8. Open Questions for Community Discussion

1. **Cross-hardware determinism:** What is the tightest practical verification tolerance $\epsilon$ between FP16/BF16 CUDA kernels and Apple Silicon MLX for `data.synth` and `eval.shard`? *[RFC-0006](0006-likelihood-audits.md) avoids the question by comparing likelihoods instead of texts.*
2. **Small-researcher bootstrap:** How much initial overdraft (starter NCU credit) should a newly vouched PhD student or independent researcher receive from their Guild?
3. **Heterogeneous runtimes:** A manifest pins one runtime digest, so an MLX worker cannot serve a job written for a CUDA runtime. How should a job declare runtimes it considers equivalent?
4. **Checkpoint storage:** Should intermediate shard outputs live on Guild-hosted S3-compatible stores, IPFS/content-addressed caches, or direct peer transfer?
