# Hearth

**Run open AI experiments on the GPUs your research group already owns.**

Hearth is a Rust CLI for sharing compute. Split a benchmark across idle
machines, follow each batch from your terminal, and collect the verified
results. Your **Guild** manages a shared queue and registers member keys.
Guilds can also share work with partners they trust.

[Install](#install) · [Set up roles](docs/setup.md) · [Join a Guild](#connect-to-your-guild) · [Terminal guide](docs/terminal.md) · [Agent tools](#agent-tools) · [v0.1.0](https://github.com/sodeyama/hearth/releases/tag/v0.1.0)

## Install

On an **Apple silicon Mac** with Homebrew, install the prebuilt commands
from this repository.

```sh
brew tap sodeyama/hearth https://github.com/sodeyama/hearth.git
brew install sodeyama/hearth/hearth
hearth
```

`hearth` opens your live dashboard. On first use it shows how to join a
Guild. `hearthd` runs a broker or worker when you start one. **Installing
Hearth leaves compute sharing off.**

[Download for Apple silicon](https://github.com/sodeyama/hearth/releases/latest) ·
[Checksums, signing and updates](docs/installation.md) ·
[Build from source on macOS or Linux](docs/installation.md#build-from-source)

## Run the Mac app from source

[Hearth Desktop](docs/desktop.md) is an internal SwiftUI build for
Apple silicon. Prepare roles, review a schedule and stop the selected
local worker from the menu bar. With an existing identity,
[prepare a membership application and check the reply](docs/desktop.md#apply-to-a-known-guild).
[Inspect a signed invitation](docs/desktop.md#check-an-invitation)
from either side without contacting a broker. Optionally [find a nearby
operator](docs/desktop.md#find-a-nearby-operator) by comparing temporary
LAN codes. Connect to a configured Guild to inspect
shared slots, follow experiments and download verified files. Prepare an
[unsigned rollout](docs/rollouts.md) and review generation and audit
costs offline. From the map, [choose one writer or a list of allowed
writers](docs/desktop.md#review-specific-members). Saving the draft
leaves it unsigned. Managed intake stays off.

## Configure a host from source

**Available in this checkout.** The published v0.1.0 commands predate
profile management. Build both binaries from the same checkout. Run
`hearth -h` for the complete offline reference or `hearth -h --json` for
the command tree and typed settings.

```sh
hearth setup plan --profile desk --role console --out desk.plan
hearth config diff --profile desk --plan desk.plan
hearth setup apply --profile desk --plan desk.plan
hearth doctor --profile desk
```

Run the **controller** where the Guild queue lives. Prepare a **worker**
profile on each computer offering compute. Use a **console** to follow
experiments. You can put all three roles on one host. Applying settings
leaves managed intake off. [Configure one or several hosts](docs/setup.md)
and verify each role separately. See the [Linux guide](docs/headless.md)
for installation on a host without a screen.

## Connect to your Guild

Ask your operator for a Guild domain and broker URL. [Create a member key](docs/guild.md#join-as-a-member)
and give the operator **only the printed public key**. Once registered,
set the identity path and broker URL in your shell. This example assumes
the broker runs on your Mac.

```sh
export HEARTH_IDENTITY="$HOME/.hearth/member.key"
export HEARTH_BROKER="http://127.0.0.1:7717"
hearth
```

Look for **LIVE** and **online**. Hearth checks for results due for
publication first, then drafts awaiting your decision, then experiments
in progress. Otherwise it opens the network view. Press **H** to check
again, **?** for controls or **q** to leave. Running jobs continue.

With a source build, you can also [apply with a signed document](docs/introductions.md#apply-as-a-member).
Use `hearth join plan` to see which Guilds can learn your handle and
public key before you sign. A Guild operator must confirm your identity.

## Try it offline

```sh
hearth tui --demo active
```

![Hearth demo with six of ten shards verified and five audited. Jo is running shard seven and Mina has leased shard eight.](docs/terminal-preview.svg)

Press **N** to advance one report or **P** to play. Try
`hearth tui --demo idle` to pick a writer with **Space** and review
a proposal with **Enter**. The people, machines and costs in **DEMO**
are fictional. It uses no key, network or GPU.

## Run an experiment

A [manifest](examples/gsm-hard-small.hearth.toml) specifies the model
revision, dataset digest, approved runtime, work per shard, audit method
and public destination. Set your author, Guild and publication target
before submitting. Review the cost and license first.

| Step | Command |
| --- | --- |
| Check a manifest locally | `hearth validate job.hearth.toml` |
| Send it to your Guild and get a job ID | `hearth submit job.hearth.toml` |
| Follow that job | `hearth tui --job "$JOB"` |
| Check credit and reserved NCU | `hearth balance` |
| Download after the digest appears | `hearth fetch "$JOB" --out artifact.jsonl` |

Set `JOB` to the ID returned by `submit`. Upload the exact artifact to the
promised public repository under the declared open license, then
[report the publication](docs/guild.md#submit-and-publish) to release escrow.

## Run a Guild

- **Offer a machine.** [Choose a runtime and start a worker](docs/guild.md#offer-compute).
  Workers accept declarative jobs with pinned runtimes. Stop the worker
  with **Ctrl+C** in its own terminal.
- **Host a group.** [Start a broker](docs/guild.md#start-a-broker) and
  register members. Keep the broker on loopback or a trusted private
  network. Use TLS between machines.
- **Work with another group.** [Connect two Guilds](docs/two-guilds.md). From source, [count eligible auditors for each shard](docs/two-guilds.md#check-the-home-audit-pool) before sending work.
  Each sets its own credit limits. For cross-Guild generation, the
  requesting Guild needs at least three eligible members besides the
  requester to audit the work.

### Why no tokens?

Members earn **NCU** (normalized compute units) for verified work and
spend them on experiments.
Positive balances decay over time. NCU cannot be transferred or
redeemed for money. The manifest sets the price per shard.

## Agent tools

For your own machines on a source build, [let an agent check setup,
compare selected devices and return one proposal](docs/managed-assignments.md#prepare-a-private-experiment-with-an-agent).
The owner controls the selection and sees exact terms in the terminal.
An agent gets a short-lived estimate. Private GPU execution stays off.

For your own scripts, use `hearth status --json`, `hearth balance --json`
or `hearth watch "$JOB" --jsonl`. Keep the shell with your member key
private.

For an AI agent, [share a limited snapshot or grant access to one job](docs/terminal.md#give-a-tool-a-limited-view).
`hearth agent --json` and `hearth mcp` work with these restricted views.
A tool can propose an experiment. Only the member can approve and
submit it. [Connect an MCP host](docs/terminal.md#connect-an-mcp-host).
For a source build, [read one shared observation](docs/terminal.md#read-one-observation-without-choosing-a-tool)
with `hearth agent --brief --summary "$COPY"`. Add `--json` for the exact
counts and owner decision. Use `hearth mcp --brief --summary "$COPY"`
to offer one read-only tool that takes no arguments.

From source, [share a 60-second stop observation](docs/terminal.md#share-one-stop-observation)
without giving a reader machine IDs, a profile or the ability to stop work.

On a source build, `hearth help setup --json` returns a [compact setup
reference](docs/setup.md#read-setup-help-from-an-agent) for local models
and coding assistants. Keep a separate receipt for each machine.

For setup, [delegate a limited setting](docs/setup.md#delegate-one-setting)
to a separate local account. A short-lived grant can allow a bounded
refresh interval without exposing the member key or giving permission
to start work.

## Status

| Capability | Availability |
| --- | --- |
| Membership | [Apply and verify the reply on a Mac](docs/desktop.md#apply-to-a-known-guild) with an existing identity or use the [CLI with checked partners on stdin](docs/introductions.md#keep-the-audience-off-the-command-line). Operators decide separately. Source only. |
| Guild invitations | [Exchange signed approvals](docs/introductions.md) from source. Inspect a file in the Mac app, TUI or JSON. Introductions grant no job access. |
| Capacity | [See generation slots shared with you](docs/capacity.md) with `hearth tui --network --profile desk` from source. One viewer per offer in an isolated private Guild. |
| Local services | [Run a controller independently](docs/setup.md#run-a-local-service), inspect its active revision and stop the exact instance. |
| Private devices | [Pair workers to one member](docs/private-devices.md), [register a separate execution key](docs/managed-assignments.md#register-a-worker-for-private-experiments), track intake on tab 4 and check [execution and returns](docs/managed-assignments.md#inspect-one-stop) with `hearth managed stop-status`. Managed computation stays off. |
| Private assignments | [Check selected devices, review a sealed proposal and follow attempts](docs/managed-assignments.md) from source. [Check local Linux observations](docs/managed-assignments.md#check-wake-observations-on-this-host) with `hearth managed host-check` or [identify a private NVIDIA pool](docs/managed-assignments.md#identify-a-private-nvidia-pool). Isolated queue only. No managed submission, GPU intake or NCU posting. |
| Private receipts | [Check unverified results](docs/managed-assignments.md#separate-received-shards-from-verified-results) from source. The controller signs each new audit draw and rejects changed samples. Owners see expired deadlines in the terminal. A detailed agent snapshot gives the count. The isolated queue pays no credit and publishes nothing. |
| Member selection | [Choose named or allowed writers and review the costs](docs/member-rosters.md) from source. Prepare signed instructions offline. No live submission through invitations. |
| Provider limits | Try credit and concurrency limits in [Trust and ledger](docs/desktop.md#try-provider-limits) or [`hearth scope limits`](docs/member-rosters.md#check-provider-limits) from source. No account access or reservation. |
| Rehearsal receipts | [Compare a local file with a signed trial receipt](docs/member-rosters.md#check-an-isolated-trial-download) using independent public keys. No production settlement or public upload. |
| Local stop | [Close intake, finish or interrupt a local check](docs/setup.md#stop-the-local-worker-slot). An emergency lock survives restarts. |
| Read-only display | [Share one experiment](docs/private-display.md) with another terminal for up to an hour. Choose phase, counts or both. |
| Profile management | Source build on macOS and Linux. Offline help, configuration plans, diagnostics and scoped local access. [Check worker eligibility](docs/setup.md#check-whether-a-worker-can-offer-compute) independently of control pairing. Saved limits alone do not enforce a hardware cap. |
| Generation and evaluation | [MLX on Apple silicon](docs/rfcs/0003-runners.md) and [vLLM on Linux with NVIDIA](docs/rfcs/0007-cuda-runtime.md) for `rl.rollout`, `data.synth` and `eval.shard` |
| Verification | Signed receipts, [numeric answers](docs/rfcs/0004-verifiers.md), repeat runs and [sampled likelihood audits](docs/rfcs/0006-likelihood-audits.md#6-what-this-does-not-prove). Sampling can miss errors. |
| Settlement | [Publication checks](docs/rfcs/0005-publication-checks.md), signed [Guild accounts](docs/rfcs/0008-work-between-guilds.md) and operator review |
| Isolated tests | [Recover a private admission](docs/managed-assignments.md#rehearse-a-private-admission) after a lost reply. [Trace a two-device assignment](docs/managed-assignments.md#inspect-automatic-distribution) and [follow a retry after restart](docs/managed-assignments.md#recover-one-interrupted-shard). [Trace four shards on CPU](docs/private-devices.md#inspect-a-four-shard-rehearsal) or [split a job between MLX and vLLM](docs/managed-assignments.md#two-owned-devices-split-one-experiment). On Linux, [guard one GPU across test profiles](docs/managed-assignments.md#share-a-single-local-guard-across-test-profiles), [interrupt a fixed container](docs/managed-assignments.md#a-fixed-container-loses-permission) or [revoke a test allocation](docs/managed-assignments.md#revoke-a-subordinate-allocation-during-computation) while retaining the host reservation. No shared intake or NCU posting. |
| Demo only | Public machine listings, selecting fictional participants and simulating an offer of compute |
| Mac development build | [SwiftUI dashboard](docs/desktop.md) for local controls, opt-in LAN codes, signed files, private offers, unsigned member drafts, experiment progress, verified downloads and member credit |
| Planned | [Mac invitation trial](docs/mac-invitation.md), work through invitations, public discovery, `train.local_step` and hardware benchmarking |

## Quickstart

From a [source checkout](docs/installation.md#build-from-source), use
**Rust 1.88+** and **Python 3.10+** to run a job without a GPU or a Guild
account.

```sh
cargo run --locked --bin hearth -- simulate examples/gsm-hard-rlvr.hearth.toml
scripts/smoke.sh
```

The first command runs a simulation. The second starts a temporary
broker and two workers, verifies four shards of placeholder output,
and checks publication and settlement locally.

[Contributing](CONTRIBUTING.md) · [Protocol](docs/rfcs/0001-protocol.md) · [Release process](docs/releasing.md) · [Apache 2.0 license](LICENSE)
