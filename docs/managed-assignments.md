# Review assignments to your own machines

**Source builds only.** The private assignment queue is an isolated
implementation of [RFC-0020](rfcs/0020-managed-assignments.md). You can
review a draft offline or inspect work in a provisioned test queue.
Managed intake stays off. The public release has no managed queue.
Normal experiments still use [the Guild workflow](guild.md).

## Register a worker for private experiments

Use a disposable controller for this source-only rehearsal. Check
`execution_registration_version: 1` in `hearth -h --json` on all three
roles. First [back up and configure the controller](private-devices.md#prepare-the-controller),
pair the worker and check its full fingerprint. Keep the owner key on
the console. Even on one machine, keep the roles' private files separate.
Registration records who can sign for a device. It creates no offer,
reservation, service, execution permission or NCU entry.

### Prepare each role independently

Obtain the private host pin from trusted local provisioning on **each**
role. Keep every pin, request and registration in a private directory
under its recipient's account with file mode `0600`. Use a regular
file with no links. Never construct it from a request, registration or status response.
Use this JSON shape for `host.json`, replacing every example value.

```json
{
  "owner": {
    "guild": {"domain": "lab.example", "key": "CONTROLLER_PUBLIC_KEY"},
    "member": "github:alice@lab.example",
    "key": "OWNER_PUBLIC_KEY"
  },
  "device": {
    "target": {"id": "DEVICE_ID", "generation": 1},
    "pairing": "FULL_PAIRING_FINGERPRINT",
    "execution": "EXECUTION_PUBLIC_KEY"
  },
  "enforcer": "HOST_ENFORCER_PUBLIC_KEY",
  "pool": "PHYSICAL_POOL_ID",
  "instance": "WORKER_INSTANCE_ID"
}
```

Check the account, generation and distinct public keys. Use the 32-digit
lowercase hex device and worker instance IDs and the full 64-digit
fingerprint and [pool ID](#identify-a-private-nvidia-pool). Pin the host
enforcer to the board. Stop here if the enforcer, pool or independently
provisioned execution key is missing. A control key cannot substitute.

In the examples, replace `read_execution_seed` with a private secret
manager command on the worker. It must pipe exactly one 32-byte seed
in hex, optionally followed by one line ending. Never paste it into
a terminal, pass it in arguments, save it to a file or enable tracing.
The command refuses regular-file input redirection.
The first command prints only the public key. Verify that key against
the worker pin. Use the current local profile revision from `config list`
after sync. Keep reporting while the owner reviews the binding.

```sh
read_execution_seed | hearth managed execution-public
hearth device sync --profile north --json
hearth config list --profile north --json
read_execution_seed | hearth managed bind-worker --profile north \
  --revision WORKER_REVISION --pin host.json --out request.json
```

### Review on the owner console

Deliver only `request.json` privately to the owner. Compare the full
binding reference with the worker through an independent channel.
Check every displayed field, including the control key and expiry.
The first command reads the signed control list. Only the second
command signs an enrollment. Replace `REFERENCE` with the exact
reviewed value. Never delegate this confirmation to an agent.

```sh
hearth managed review-binding --profile desk --pin host.json --request request.json
hearth managed review-binding --profile desk --pin host.json --request request.json \
  --confirm REFERENCE --out registration.json
```

### Record the approved binding on the controller

Deliver only `registration.json` privately to the operator. Check the
reference independently. Use the current controller profile with
private device control enabled and its existing database and key.

```sh
hearth config list --profile control --json
hearth managed register-binding --profile control --revision CONTROLLER_REVISION \
  --pin host.json --registration registration.json --confirm REFERENCE --json
```

Finish within 15 minutes of the worker proof. First registration needs
a control report less than 45 seconds old and no outstanding stop
acknowledgment. After a lost reply repeat the exact registration.
`created: false` and the original `registered_at_ms` identify a replay.
A new binding requires a fresh generation and execution key. Verify the
active inventory on the owner console. Revocation removes the device
from that view.

The isolated worker check compares the local pairing with the controller's
current execution record. A signed file alone cannot pass. This check
currently needs an in-process controller. It covers a single slot, the exact
recipient, memory, schedule, daily allowance, idle state, power,
temperature and load. A host authority must separately approve all
worker profiles for a pool at one fixed time offset. The lowest daily
limit applies even while busy or outside a profile's hours. Zero blocks
the pool. Replacing the set cannot raise today's ceiling. The registration
commands do not install a host authority or approve the profile set.
Unknown or stale evidence blocks the check. It
does not establish physical exclusion or a shutdown deadline.
**Managed intake remains off.** See [the registration protocol](rfcs/0020-managed-assignments.md#8-provisioning-an-execution-binding).

## Choose devices

A console needs the [owner profile](private-devices.md) and a controller
with private device control enabled. Both builds must support managed
observations. Check capabilities in `hearth -h --json`. A signed enrollment
is distinct from a control-only pairing. Pairing a device or completing
a CPU rehearsal cannot enroll it for managed execution.

```sh
hearth managed inventory --profile desk --json
hearth managed inventory --profile desk --out machines.json
```

An empty list is normal without separately enrolled execution keys.
Registration grants no permission to share. This file is a private
snapshot. Keep its salt with this draft and export a new file for
another experiment. A device row gives no guarantee of capacity,
availability or current consent.

Use an unsigned `hearth/v1alpha2` template with exactly one named writer
matching the account in that inventory. Use no external scorers. Replace
the value of `scheduling.assignment.device_scope` with the literal
`"@owner_devices@"`. The scope is the only variable in the template.
See the [assignment rules](rfcs/0011-scoped-assignments.md) for the
remaining fields. Keep the original signed files separate.

```sh
hearth tui --managed-draft draft.toml --inventory machines.json
hearth managed preview draft.toml --inventory machines.json --device "$FIRST" --json
hearth managed preview draft.toml --inventory machines.json --device "$FIRST" --device "$SECOND"
```

Use the full device IDs shown by the inventory. In the terminal, arrows
move, Space toggles a device, 1 keeps only the current device and x
clears the selection. Enter shows the review. Esc returns to selection.
Use `--select ID` for each initial choice and `--once` for plain text.
There is no implicit target. Changing the devices, their generation,
the salt or any other manifest byte changes the proposed job.

Check the two components of the NCU estimate. Writing is priced per
shard. The audit estimate covers two likelihood scores for every shard,
using the actual size of the last shard. Long answers can reduce the
sample. A third score can cost more. This estimate neither reserves a
balance nor sets a spending limit. A preview cannot sign a manifest,
admit a job or enable a worker.

## Prepare a private experiment with an agent

The owner runs the `managed` commands. Give a reader only the single
file explicitly exported for that reader. Use a separate account or
machine with no access to the console, identity, inbox or source files.
A person or model with full access to your shell already has your
authority. Keep private files out of shared folders. A copied snapshot
cannot be recalled.

### Check setup without starting anything

Use a source build with `agent_setup_version` 1 to examine saved help
from a machine you control or one local profile.

```sh
hearth -h --json > installed-help.txt
hearth managed handoff-setup --catalog installed-help.txt --out build-view.json
hearth managed handoff-setup --profile desk --out setup-view.json
hearth agent --brief --summary setup-view.json --json
```

The reader can ask for `hearth_get_setup`. A build may need an update
even if two executables report the same package version. The v0.1.0 tag
prints plain help for this command. Unrecognized text is an error.
A missing profile, an unconfigured role and an unsupported runtime have
different remedies. The diagnosis reads no live GPU measurements.
Review any changes under the [setup workflow](setup.md) separately.
Creating an observation never starts a service or enables sharing.

### Check availability for an explicit selection

The owner needs the template, inventory and exact IDs from
[Choose devices](#choose-devices). The CLI first asks the pinned home
controller which reads it supports. An older controller may refuse.

```sh
hearth managed handoff-capacity draft.toml --profile desk \
  --inventory machines.json --device "$FIRST" --device "$SECOND" --out capacity-view.json
hearth agent --summary capacity-view.json --brief --json
```

Use `--empty` in place of all `--device` options to check a deliberately
empty selection. An unreachable controller yields no new file. A read
can fail if the two clocks disagree. Take a new observation after
correcting the issue.

The owner sees one reason per selected device. The reader can ask
`hearth_get_capacity` for counts for up to 45 seconds. A stop request,
confirmed intake closure and release of a GPU are separate events.
Consult the [stop evidence](#inspect-one-stop) for execution and
return. The controller cannot certify exclusive GPU availability.
Even a matching offer is unconfirmed. This observation reserves no
resources and incurs no charge.

### Seal one proposal for review

```sh
hearth managed handoff-draft draft.toml --inventory machines.json \
  --device "$FIRST" --device "$SECOND" --profile desk --inbox ./owner-inbox --out proposal-view.json
```

Use the same explicit set that you reviewed. Repeat `--device` for
additional devices. The private `managed-v1` inbox subdirectory holds
the exact template and inventory sealed to this profile, account,
controller and directory.
The seal cannot submit work. Keep the inbox in place. Use a new private
inventory and output name to change the proposal.

In the isolated reader environment, choose the CLI or MCP.

```sh
hearth agent --brief --summary proposal-view.json --json
hearth mcp --summary proposal-view.json
```

`hearth_capabilities` returns the one allowed template reference.
Call `hearth_prepare` with that `template` or `hearth_get_draft` with
the returned `draft_id`. Retrying gives the same reference and quote.
Extra scoring may cost more. Duration, budget and bond are unknown.
Setup and proposal copies expire after 15 minutes. They describe the
instant of export. They cannot show a subsequent decision.

On the same installation, retry with the same files, device set and
inbox, using a new output name. This recovers the same proposal and
deadline. Request a fresh inventory after changing an input, rejecting
a proposal or reaching its deadline.

In your private terminal, use the original draft ID printed by the
owner command. Confirm the exact devices, license, public destination
and estimated costs on screen.

```sh
hearth tui --profile desk --inbox ./owner-inbox --managed-review "$DRAFT_ID"
```

Use `j` and `k` to scroll. Use `R` then `Y` to reject the proposal
locally, or `Esc` to cancel the confirmation. Add `--once` for a
single printout without a decision. No key approves, submits or pays for a managed job.
Each provider must consent separately on the machine it owns.

## Rehearse a private admission

Source tests can use a disposable console and controller to walk a
sealed proposal through an admission and a lost reply. This is an
in-process library path. No client can send an admission to a live
controller. `managed_submission` and `managed_intake` remain false.
The exercise leaves the four shards queued. It launches no worker,
publishes nothing and posts no NCU.

```sh
cargo test --locked --workspace --lib an_owner_recovers_one_admission_after_both_sides_restart
cargo test --locked --workspace --lib broker::managed::tests::trial
cargo test --locked --workspace --lib an_old_generation_cannot_approve
```

One proposal selects two of three registered workers. The controller
and each selected worker prove support for the exact proposed order.
Only an owner signature can complete it. The owner journal saves the
request and consumes the proposal before dispatch. The console
rechecks the account, controller pin, identity file and current
profile inside that transaction. An interruption can leave
the owner with an unresolved request, even if no bytes were delivered.
Require an authenticated lookup of the original decision.
Silence or a signed absence keeps that request unresolved.

After a display setting changes, reopen the original proposal with
`hearth tui --managed-review ID --profile NAME --inbox DIR`. The
console can show a recorded trial decision after checking the current
identity, original inbox, proposal seal, home and saved request. That
view is status only. A pending proposal from an older profile cannot
be approved under the new one.

The broker saves a single decision per owner key and reference. A
redelivery can recover the original receipt. It cannot add work. A
new generation cannot inherit an earlier approval. A positive receipt
confirms queue insertion only. For timing measurements on ten thousand
open shards, run the optional isolated check.

```sh
cargo test --locked --workspace --lib measure_trial_recovery_over_ten_thousand_shards -- --ignored --nocapture
```

See [the admission protocol](rfcs/0020-managed-assignments.md#9-isolated-admission-rehearsal)
and [how to back up before upgrading](headless.md#upgrade-recover-or-remove).

## Trace a reservation through assignment

The isolated controller and a disposable host book can rehearse a
signed assignment. The test models the host authority. It does not
control an actual GPU. Live managed intake and submission stay off.

| Last durable fact | Recovery |
| --- | --- |
| Host intent recorded | Look up that intent. An unknown grant holds the slot. |
| Booking granted | Recheck the same holder, pool, epoch and worker conditions before claiming. |
| Claimed, no poll recorded | Cancel this booking before proving that no process started and returning the reservation. |
| Poll recorded, no answer | Sign a fresh lookup for the exact saved poll. Even a signed absence leaves it unresolved. Do not resubmit or return it. |
| Waiting or refused | Prove that no process started, return the reservation and confirm the return. |
| Grant recovered after a disconnect | Save the answer and grant reference together before recording an exit. A recovered grant cannot start work. |
| Returned before launch | Present the matching handback and surrender to the controller. Repeat that same settlement if its reply is lost. |

Run the isolated storage, concurrency and recovery checks from a source
checkout with Rust installed. Tests use loopback and temporary directories.
Keep those directories private even if your shell normally allows group
writes. The check script does this automatically. The last command
exercises the cooperating host guard on Linux only.

```sh
(umask 077 && cargo test --locked --workspace --lib reservations::tests::pilot::intents)
(umask 077 && cargo test --locked --workspace --lib broker::managed::tests::trial_dispatch)
(umask 077 && cargo test --locked --workspace --lib reservations::tests::release::physical)
```

Keep the original local day, effective allowance, charged time and
cutoff with the intent. A later grant must also satisfy the current
limits. A smaller allowance can prevent a booking after a restart.
A failed usage check still records its observation time. Earlier
observations cannot authorize a claim or a poll.

Cancellation before saving a poll prevents dispatch. If the poll was
already recorded, stop locally and check the controller decision before
reporting the exit or returning the pool. Both the worker and the local
reservation authority must sign the same dispatch. Check the shorter
expiry of the reservation and signed hold against the latest local
sample, including its error. After cancellation, even a late answer
must be confirmed by lookup before its first recording. The initial permit
lasts at most 60 seconds. Execution and the shutdown allowance together
must fit strictly inside the shortest deadline. The worker checks that
budget again against the actual permit and the original admission when
a signed lookup returns an allocation.

Only a pristine shared test book can enter this mode. Never replace or
delete a live book to clear a pending intent. Older readers reject
the new host pin. See [reservation history](rfcs/0019-reservation-stop.md#7-reserving-for-an-isolated-admission)
and [the dispatch protocol](rfcs/0020-managed-assignments.md#10-dispatch-for-an-isolated-admission).

## Inspect automatic distribution

The rehearsal takes a fixed, signed list. Each eligible device asks
for one shard. An unselected device asking first cannot acquire work, even with
its own signed dispatch and a valid reservation.
A positive time estimate includes the shutdown margin. Without a
fresh physical reservation, even a compatible device must wait.

The local controller can explain the wait for each original offer
using `Broker::trial_distribution`. Two occupied pools can leave work
queued even after their permits expire. Each offer shows occupancy
separately from its wait reason. Requesting a stop or closing intake
does not clear a pool. The controller must verify a matching handback
and surrender. Reading the explanation
does not consume a reservation or expand the selection.

Starting a controller with device control applies its configured
failure limit across existing connections. An open shard that has
already reached the new ceiling stays exhausted after a later
increase. A registration command alone cannot change that ceiling.
Return a held reservation even after a policy change. The controller
checks the saved handback and surrender before a retry. If it cannot
verify the record, preserve the private books and reconcile the
original attempt. Do not create another job to clear the error.
See [the schema upgrade procedure](headless.md#upgrade-recover-or-remove).

```sh
(umask 077 && cargo test --locked --workspace --lib three_paired_devices_two_selected_writers -- --nocapture)
```

This check uses three temporary identities, two selected runtimes
and the four shards of the comparison manifest. It stops before
model launch and returns the unstarted grants. It cannot establish
device performance or successful inference.

To exercise the agent CLI, private review and two returns together,
use a fresh build. The test creates private temporary profiles and
loopback controllers. It uses test keys for both approval and refusal.
It does not read your console profile.

```sh
cargo build --locked --bin hearth
(umask 077 && HEARTH_TEST_CLI="$PWD/target/debug/hearth" \
  cargo test --locked -p hearth-cli --lib terminal_trial_decisions_use_the_persisted_receipt \
  -- --ignored --nocapture --test-threads=1)
```

If you changed the Cargo target directory, set `HEARTH_TEST_CLI` to
the absolute path of the binary you just built. The reader of each
export sees four queued shards, then two held, one held and none
held after both handbacks. Received and verified counts remain zero.
The proposal summary stays frozen at its original state. The check
also compares the CLI with both supported MCP versions at each
step. Both owner views show the same totals and only the chosen
targets. A reader of a progress export cannot fetch a draft. A reader
of a draft cannot list jobs. Neither can submit work.

See [selection rules](rfcs/0020-managed-assignments.md#11-filling-a-private-selection).

## Recover one interrupted shard

After a controller restart, check the [owner's view](#follow-one-experiment)
before retrying. A lost reply can leave a reservation held. Repeat the
original poll to recover its answer. Even a saved grant needs a fresh
authority check before launch. Repeating a waiting poll still yields
the same wait after the reservation returns.

For the [private writer queue](rfcs/0020-managed-assignments.md#331-reusing-an-unfinished-slot),
match the signed host return to the attempt. Before permit expiry,
reopening the shard also requires a signed surrender from the execution key.
A finished result always needs delivery or explicit surrender. A timeout
alone cannot free a slot. The dispatch rehearsal above requires proof
that the work never started and a signed surrender.

The controller checks every earlier attempt before retrying a shard.
If records disagree or the clock precedes a recorded return, preserve
the controller and host records. Reconcile the original attempt before
polling again. Replacing an order must wait for the last return across
all its shards. It keeps earlier failures and accepted results.

Run the controller test with two simulated workers and four shards.

```sh
(umask 077 && cargo test --locked -p hearth-daemon --lib \
  only_the_returned_shard_can_move_to_the_other_writer_after_restart \
  -- --nocapture --test-threads=1)
```

Only shard 2 can move to the other selected worker on a new poll.
With time and attempts left, all four receipts end up pending audit.
With a lower failure limit or an expired order, three receipts remain
and no new grant is issued. The test uses synthetic output and records
no credit. See [the paired trial](#two-owned-devices-split-one-experiment)
for instructions on using two machines.

When the order expires, the owner still sees the last attempt and any
missing return. The shard list and the device map flag queued shards
as expired. The JSON phase stays `waiting` or `retry`. Compare
`as_of_ms` with `page.order_expires_ms` before interpreting it.
Both handoffs request owner review if an expired order has queued or
held work. Only `managed handoff --detail` includes `order_expired`.
Neither handoff includes the individual deadlines. Reaching the retry
limit also calls for owner review. Renewing an order cannot reopen an
exhausted shard.

To check the terminal after a restart, build the matching CLI and run
the following test on macOS or Linux with Python 3.10 or later. It
switches views in a temporary terminal and checks both types of
exports with each MCP reader. If you use a custom Cargo target directory,
substitute the absolute path to its debug directory below.

```sh
cargo build --locked --bin hearth
(umask 077 && HEARTH_BIN_DIR="$PWD/target/debug" \
  cargo test --locked -p hearth-daemon --lib \
  expired_private_order_in_the_terminal_and_agent_summary \
  -- --ignored --nocapture --test-threads=1)
```

## Follow one experiment

Supply a job ID from the private queue. An unsigned preview has no
observations. The console reads the exact identity, endpoint and pinned
controller key from its profile. No live device choices are inferred
from an old inventory file.

```sh
hearth managed status "$JOB" --profile desk --json
hearth tui --profile desk --managed "$JOB"
hearth tui --profile desk --managed "$JOB" --once
hearth tui --profile desk --managed "$JOB" --by-device --once
```

Press **d** to switch between the shard list and its device map.
The map shows the last attempt for each shard on this page, grouped by
device ID and generation. A device without rows here might have work on
a different page. The switch itself makes no new request.

Use `[` and `]` to move between pages, j and k to scroll and q to exit.
The status command returns up to 64 consecutive shards, with the next
zero-based offset in `next`. Pass that offset to `--from`. Counts cover
the entire job at the time of that read. A later page can have newer
totals. A disconnect clears private data. The terminal retries the
read and restores the selected view after a successful response.

| State | Evidence |
| --- | --- |
| Waiting | No assignment yet. |
| Assigned | The controller granted work. It has no start report. |
| Start reported | The worker signed a start for this attempt. Present GPU use is unknown. |
| Awaiting return | Stop requested or permit expired. The slot remains held. |
| Retry | The controller recorded return and reconciliation. A new grant uses a higher attempt number. |
| Pending audit | The result and handback were accepted. Independent verification is outstanding. |
| Audit expired | The deadline passed without independent verification. The receipt remains available. No retry or credit follows. |
| Exhausted | The retry limit was reached. No verification was inferred. |

## Observe a reservation during a local trial

For the supervised trial, bind an inert unit to the signed grant in
the local book. Only then can the host supply a separate observation
of that grant, unit and reservation. An observation of an unassigned
hold cannot start this monitor. Both prelaunch checks still apply.

For a shared trial, the host can install a schedule on an unused
reservation book. The open booking, hold, attempt and unit then share
one transaction boundary. Losing the issue clock, changing the wake
generation or cancelling that booking prevents a new claim. Cancellation
from another process leaves a claimed slot occupied until the original
exit, return and receipt agree. This coordinates callers using the same
trusted book. It cannot exclude another user of the physical GPU.

The monitor can only stop work. It cannot renew a permit or confirm
an exit. The observer checks the configured authority away from the
runner timer. A silent observer expires even if the process reading the
reservation blocks. A mismatched reply or a dropped source interrupts
the attempt. A delayed reply cannot revive it.

The timer checks its own elapsed time as well as the host timestamps.
In the supervised MLX trial the thread holding the child handle
waits at most 250 ms for a clock reading, less if the previous
deadline arrives first. A stalled reader cannot hold up a stop
indefinitely. Maximum silence, this read budget, polling and exit
confirmation must fit inside the shutdown allowance.
A host also has to bound actual interruption,
including scheduling delays. Keep the GPU reserved through a verified
exit and an exact handback. A late result, process ID or a successful
control request cannot replace these checks.

The fixed drivers have an [independent timer](rfcs/0019-reservation-stop.md#24-an-independent-limit-inside-each-fixed-driver).
The host sends the original cutoff with the input. A delayed start
leaves less time. The driver checks the limit before loading a model.
If a parent or clock reader disappears, a timer firing still requires
separate exit evidence. Neither the timer nor an expired ticket can
release the slot.

The local MLX tests exercise these decisions with trial reservations
and a fixed model. They do not certify a pool or protect an executor
at wake. No hosted worker subscribes to a live booking service and
intake stays off. See [booking observations](rfcs/0019-reservation-stop.md#21-local-reservation-observations-during-an-attempt)
and [clock reads](rfcs/0019-reservation-stop.md#22-an-unresponsive-local-clock-during-an-mlx-run).

## Inspect one stop

Use the full request ID from [the owner's private stop history](private-devices.md#verify-a-stop).
These are read-only commands. The terminal refreshes until you press
**q**. Use **j** and **k** to scroll on a small display.

```sh
hearth managed stop-status REQUEST_ID --profile desk --json
hearth tui --managed-stop REQUEST_ID --profile desk --once
hearth tui --managed-stop REQUEST_ID --profile desk
```

The live view uses the original device generations. It clears on loss
of the controller or owner profile. A new device cannot complete an
old stop. Each reply includes one controller time, a stop revision
and the following counts. Check all of them in the same reply.

| Example | What the controller can establish |
| --- | --- |
| Intake closed 2/2 | Both machines acknowledged the request. |
| Execution confirmed 1/2 | One has verified evidence of exit or of being idle at its barrier. One remains unconfirmed. |
| Return confirmed 1/2 | One assigned reservation has a verified handback. Idle machines need no handback. |

A fresh version of the controller cannot recover execution evidence
from an old stop. Ordinary device registration and heartbeat reports
can only advance intake. In the isolated queue, matching execution and
host attestations can advance execution. The local receipt must match
before a worker attests a return. A controller must also see the signed
handback in its assignment history. This test path has no public upload
route, production GPU intake or remote unlocking. A missing reply is
never permission to start another attempt.

Only the owner can ask for this live view. The reply omits device,
host, grant and pool identifiers. Do not give the owner profile to
an agent. Instead, [share one historical stop observation](terminal.md#share-one-stop-observation)
for 60 seconds. For job-level summaries use the separate handoff below.

### Recover an unsent return

In a local managed trial, the worker can save a signed return
observation in the same private book as the reservation. A saved
observation does not update the owner's counts. The controller needs
both the intake acknowledgement and the handback for that exact
attempt. A confirmed no-start is valid if the host fenced late launch.

On reconnect the trial tries one pending observation first. Rotation
keeps a refused observation from blocking later stops. Continue
reconciling handbacks and delivering results even if the controller
cannot accept that observation yet. A finished grant still needs
acceptance or an explicit surrender. Expiry alone is insufficient.

Only the original controller can confirm the same observation after
a lost response. A revoked registration can recover a prior acceptance
but cannot submit new evidence. A later job on that host keeps its own
reservation. Other hosts and the owner console cannot take over this
queue. The trial uses an in-process controller and has no upload route.

## Give one tool a limited observation

Keep the inventory, owner JSON, raw job IDs, identity and private profile
out of the tool environment. The owner can export a fresh file for one
reader. A copy expires after 15 minutes and cannot be recalled.

```sh
hearth managed handoff "$JOB" --profile desk --out reader.json
printf '%s\n' '{"op":"hearth_list_jobs"}' | hearth agent --summary reader.json --json
```

The existing read-only agent and MCP tools see an opaque reference and
aggregate progress. Pending audits count as open work. They receive no
identities, device IDs, job text, prices, signing authority or stop
controls. Isolate tools from owner credentials and the owner's terminal.

### Separate received shards from verified results

Check `data.capabilities` in `hearth -h --json` on the owner and reader
machines. Detailed snapshots require `agent_managed_progress_version` 1.
To include expired audits, both builds also need
`managed_audit_expiry_version` 1. Earlier detailed readers reject that
field. Use the default handoff above for a reader limited to ordinary
progress.

```sh
hearth managed handoff "$JOB" --profile desk --detail --out progress.json
```

Give the intended reader just `progress.json`. On that isolated account
or machine, open it with one of these commands.

```sh
hearth agent --summary progress.json --brief
hearth agent --summary progress.json --brief --json
hearth mcp --summary progress.json
```

Five counts add up to `total`. Treat an absent `audit_expired` as zero.

| Field | Meaning |
| --- | --- |
| `queued` | Waiting for an assignment or a safe retry |
| `held` | Assigned or awaiting return. Current GPU activity is unknown |
| `pending_audit` | Received and still waiting for independent review |
| `audit_expired` | Received, then unverified at the deadline. Omitted when zero |
| `exhausted` | Retry limit reached without a receipt |

`open` counts queued, held and pending audit. `received` counts pending
and expired audits. `failed` counts expired audits and exhausted attempts.
These overlap. For instance, if three of four receipts timed out and
one still awaits review, the reader sees four received, one open and
three failed. The isolated queue reports zero verified and audited,
no settlement, no artifact and no publication. Any audit expiry,
exhausted attempts or an expired order with queued or held work calls
for owner review. The default export shows the failure count without
the reason.

The controller takes `controller.policy.audit_window_hours` at first
acceptance. The default is 24 hours. A value of zero ends the wait
immediately. Replays, order renewals and later settings cannot extend
the window. The owner's page includes `audit_deadline_ms` for each
expired return. The reader gets the count without individual deadlines.
After housekeeping records expiry, a clock earlier than that deadline
makes the observation unavailable. Before then each view reflects
the clock when it was taken.

The home controller signs the exact answer positions selected for audit,
along with the slot, receipt reference and original review duration.
This stays on the controller. The worker still gets the same receipt.
Older records have only a comparison copy from the
[schema upgrade](headless.md#upgrade-recover-or-remove). It can
detect changes made after migration. It cannot prove what was
selected before then.

If a selection changes, even to another possible sample, the controller
refuses to replay the receipt or report the job. This applies to every
page. Keep the original submission and the stopped database backup.
Check the controller version and recover the matching records before
retrying the same read. Never substitute an empty report, draw a new
sample or rerun a received shard to repair a missing observation.
The selection alone gives no evidence of an independent score.

Compare the export time with the controller view. A reader needs a
new file and a new MCP session for a later observation.

The full tools are `hearth_capabilities`, `hearth_list_jobs`,
`hearth_get_job` and `hearth_changes`. Use only the reference from
the list and its cursor. For a reader without tool support, review
and share just the plain text of `--brief` if appropriate. A text copy
remains readable after the original grant expires.

For an automated status report, keep `observed_at`, `expires_at` and
the fields in `jobs[0]` from the same `--brief --json` response. Read
`received`, `verified` and `next` directly. If an assistant writes the
prose, check its numbers against those fields before using the report.
A new export has a fresh reference. Only the owner can establish that
two observations belong to the same experiment. A reader cannot infer
that link from matching counts.

### Exercise the terminal connection

From a source checkout, use an isolated controller and two synthetic
devices to exercise a disconnect and reconnect. The test needs Python 3
and a pseudo-terminal. It uses no GPU.

```sh
cargo build --locked --bin hearth
HEARTH_TEST_CLI="$PWD/target/debug/hearth" cargo test --locked -p hearth-cli --lib \
  one_private_page_survives_switches -- --ignored
```

With a custom Cargo target directory, pass the absolute path to its
debug binary. The test compares the grouped and shard views, the
counts-only CLI and the MCP response.

## Check recovery from a checkout

Run these commands from the repository root with Python 3.10 or newer.
Use a private test account on the host. The tests create their own
temporary identities, databases and loopback listeners. Keep the logs
private. The first three checks and the first receipt comparison run
without a GPU.

### A worker leaves during an experiment

```sh
cargo test --locked --workspace --lib two_local_devices_finish_four_slots_once \
  -- --test-threads=1
```

Look for one passing test. The controller accepts one result before
restart. A replay recovers that same receipt. Only the interrupted
shard can be assigned again. The worker with the first receipt also
returns the three remaining results after restart. Both workers share
an owner and cannot act as independent auditors.

### Two operators decide who can work

Build the binaries from this checkout. For a custom Cargo target
directory, substitute its absolute debug path in the export below.

```sh
cargo build --locked --workspace --bins
export HEARTH_BIN_DIR="$PWD/target/debug"
cargo test --locked --workspace --lib \
  -- --ignored --test-threads=1 signed_cross_guild_ owner_terminal_and_agent_
```

Check the per-crate summaries for two owner views and five paired
tests. A two-member introduction alone must leave generation blocked.
With eligible test reviewers the [selection trial](member-rosters.md#what-the-automatic-trial-decides)
can choose work in both directions. The terminal checks separate a
closed intake from a confirmed exit and a verified reservation return.

### A return arrives out of order

```sh
cargo test --locked --workspace --lib pilot::stops:: -- --test-threads=1
```

Look for seven passing tests. They cover both orders of arrival for
the intake acknowledgement and handback. The same proof can recover
a lost response. A pending stop gets the first retry. If it fails,
the owner can still recover a receipt for an earlier result. An old
return cannot free a later reservation, add another exit or confirm
that a second, silent host has returned its slot.

### Compare an owner's receipts with the agent's counts

Use the same checkout for the CLI and the tests. Set `HEARTH_BIN_DIR`
to the absolute directory containing the debug binary. This test uses
two local test workers, a temporary controller and no GPU.

```sh
cargo build --locked --bin hearth
export HEARTH_BIN_DIR="$PWD/target/debug"
cargo test --locked -p hearth-cli --lib agent_observes_an_interrupted_queue_ \
  -- --ignored --nocapture --test-threads=1
```

After the controller restarts and the interrupted attempt is returned,
one shard has a receipt and three are queued. Only the interrupted shard
needs a second attempt. The last detailed snapshot must show four
receipts, four pending audits and zero verified shards. The next
action is `await_audit`. The default snapshot still shows four open
and `wait`. Both report that no artifact is ready. The detailed
snapshot also records that nothing was settled or published.

The test checks both terminal layouts and exports a default handoff
and a detailed handoff for each observation. It starts the CLI and MCP
readers in a separate temporary directory with one file at a time.
Both readers must agree with the owner's counts. The test also checks
that an unrelated reference fails. This exercises the file contract
under the same OS user. Use separate accounts to isolate an actual
reader.

Keep the same binary directory to check an audit policy change on
restart. The following CPU test changes only its temporary controller.
Leave the policy of any running Guild in place.

```sh
cargo test --locked -p hearth-cli --lib the_owner_and_agent_agree_after_an_audit_window_change_ \
  -- --ignored --nocapture --test-threads=1
```

One test worker returns all four results. The other is interrupted.
The first receipt retains its original window. Only the next three
use zero hours. Check for four received, one awaiting audit, three
expired, zero verified and `owner_review`. The interrupted attempt
still needs exactly one retry.

On an idle Apple silicon Mac, the following variant runs one local MLX
worker with the fixed model. Prepare the cache as described below and
keep `HEARTH_BIN_DIR` set. It also checks the initial queue and the first
receipt before interrupting the next shard. The receipt count must
stay at one across the interruption. These tests use an isolated
queue and test reservations. Managed submission stays off.

```sh
HEARTH_WORKER_DATA="${HEARTH_WORKER_DATA:?set the test cache path}" \
  cargo test --locked -p hearth-cli --lib agent_observes_an_interrupted_mlx_ \
  -- --ignored --nocapture --test-threads=1
```

To repeat the policy change with the same MLX worker, replace the
test filter `agent_observes_an_interrupted_mlx_` above with
`audit_expiry_after_one_mlx_receipt_`. The controller accepts the
last three receipts with a zero-hour review window. It restores the
default before each replay. Expect the same counts as in the CPU test.

### A local booking observer disappears

The next check runs real MLX computation on Apple silicon. Use an
idle Mac with a disposable `HEARTH_WORKER_DATA` directory. Prepare
the fixed runtime and model using the [GPU smoke test](two-guilds.md).
Keep the same absolute cache path and the binary directory from
the operator test.

```sh
HEARTH_WORKER_DATA="${HEARTH_WORKER_DATA:?set the test cache path}" \
  cargo test --locked --workspace --lib -- --ignored --nocapture --test-threads=1 \
  one_real_writer_retries_ monitored_mlx_reaps_ mlx_closed_intake_ \
  mlx_simultaneous_supervisor_ mlx_clock_stalls_ mlx_parent_pipe_loss_ \
  an_armed_driver_stops_
```

Look for three worker tests and four supervisor tests. They exercise
controller restarts, silent or inconsistent booking observations, a
missing second worker, a stalled clock reader and the loss of the
process watching the driver. No partial output can be accepted after
an interruption. After loss of the booking, an exit still requires
a separate return. These checks use simulated bookings. They cannot
establish exclusive control of a GPU, guarantee a wake fence, or
authorize remote computation.

### Check wake observations on this host

```sh
hearth managed host-check --samples 20
hearth managed host-check --samples 20 --json
```

Run this diagnostic on the machine that would do the work. It does
not need a profile, operator key, scheduler or GPU. With
`host_observation_version` 1 in `hearth -h --json`, request 2 to 600
samples, default 2. The first is immediate. Each additional sample
waits about 100 ms. A series stops at the first failed reading. A
success exit code means the command produced a report. Interpret
`observation` before using it.

| Observation | What the operator can conclude |
| --- | --- |
| `consistent` | The Linux boot and wake observations agreed during this series. |
| `unavailable` | The initial evidence or a recognizable sleep mode list could not be obtained. |
| `inconsistent` | A subsequent read failed or the clocks, generation or sleep modes did not agree. |
| `sampling_gap` | A sample took at least 250 ms, including any wait. Try again when the host is responsive. |
| `unsupported` | This Linux check does not apply to the current OS. |

`requested` and `accepted` count samples. `max_gap_ms` includes the
initial read and reports null when there is no interval. `sleep_modes`
lists recognized names only for a consistent series. The kernel listing
describes available mechanisms. Boot IDs, counters and timestamps stay
private. A gap in a monitoring process cannot tell you whether the
machine slept.

Even a consistent series leaves `supported` and `managed_intake`
false. Exclusion of other tenants, stopping an orphan by a hard
deadline, blocking execution on wake and safe handoff are separate
host requirements. See [RFC-0019 §2.6](rfcs/0019-reservation-stop.md#26-operator-observation-of-a-local-host).

### Identify a private NVIDIA pool

Build the CLI from this checkout. For this trial, use one whole NVIDIA
GPU on the host. Check the full UUID against your own device
inventory. Derive a pool ID locally.

```sh
set -o pipefail
cargo build --locked --bin hearth
nvidia-smi --query-gpu=uuid --format=csv,noheader | target/debug/hearth managed nvidia-pool --json
```

The command reads one line from standard input. Plain output is the
64-character ID alone. JSON includes `pool`, `reserved: false` and
`managed_intake: false`. An empty list, multiple entries, a device
index, a partition or a shortened UUID fails with exit code 2.
Keep the pool ID private. A matching ID identifies a board. Check
availability, exclusive control and the end of the reserved window
separately.

Before the first trial, save the **reviewed** plain ID as
`nvidia.pool` in the private test worker data directory. Keep it
across trials. Do not overwrite an existing pin on a mismatch. Check
the inventory again if a board changes and enroll the new pool.
The writer checks the local inventory against the pin and the signed
assignment. It requests that one UUID from Docker and checks the
request at each inspection, including both observations of exit.
This profile leaves the ordinary worker and calibration probes unchanged.

### Share a single local guard across test profiles

Use one persistent, private `HEARTH_WORKER_DATA` directory for all
the Linux trials on that board. Keep the directory on a local disk
under the operator's control. Run the writers in the same host network
namespace. Each writer must claim the board before it opens the input.
A second writer in that namespace cannot claim the same board through
another profile or a different reservation book.

The live guard holds a local socket. An independent marker in
`host-slots/trial-claims.db` survives a crash. A clean return clears
the marker only after checking the original book, exit and receipt.
A scheduled run also needs the scheduler's acknowledgement. If a
writer crashes or handback fails, keep the board isolated for operator
reconciliation. Never remove a marker or switch directories to retry.
These checks apply to cooperating trials only. They cannot stop direct
GPU access from another process.

The trial also needs a readable kernel boot ID and suspend counter.
Check access without starting a GPU job.

```sh
cargo test --locked -p hearth-daemon --lib \
  the_kernel_observation_remains_consistent_while_awake -- --ignored
```

Expect one passing test on Linux. Missing or inconsistent observations
block the writer. A wake detected after resume cannot prevent a driver
from running first. Keep the machine awake for the entire test.

### A fixed container loses permission

Use a dedicated Linux test slot, the pinned NVIDIA image and weights,
and a local Docker Unix socket. The checkout needs read access to the
existing runtime and model cache. The test creates and removes only
its own containers after matching their exit evidence. Keep the logs
private. If exit is unknown, keep that slot isolated until the operator
can reconcile the exact container. Do not retry the same start.

```sh
export HEARTH_WORKER_DATA=/absolute/path/to/private-worker-data
export HEARTH_TEST_DOCKER_SOCKET=/var/run/docker.sock
test -s "$HEARTH_WORKER_DATA/nvidia.pool" &&
  cargo test --locked -p hearth-cli --lib -- --ignored --nocapture --test-threads=1 \
    a_bound_container_only_returns_ a_durable_trial_booking_is_returned_
```

Expect two passing tests. The first tests a closed gate, a revoked
grant, corrupt or missing output and a complete answer. Only the last
case can deliver a result. The second keeps the outer allocation in
place and installs the trial schedule in the local reservation book.
It checks utilization on the pinned board between two matching
observations of GPU clients, then matches their host PIDs to the
exact running container. Allow up to 25 seconds for that observation.
The trial reports an error if it only sees container startup. Check
for GPU clients again after confirming exit and before handback.

The cases cover expiry, a silent observer, cancellation by a separate
process and a fresh attempt. Compare the first observed activity,
withdrawal, exit and return times separately. A competing request must
wait for the original return and acknowledgement.
No test releases an external reservation or authorizes a shared GPU.

An additional CPU check uses the same local Docker socket and a
preinstalled image with Python. Set `HEARTH_TEST_DOCKER_IMAGE` to
the full local image ID (`sha256:` and 64 lowercase hex digits).

```sh
cargo test --locked -p hearth-daemon --lib the_driver_limit_survives_ \
  -- --ignored --nocapture --test-threads=1
```

This check drops the attachment and simulates an unavailable observer.
The original observation stays unconfirmed. A separate observer checks
the exact container's exit before removing it.

### Observe an existing allocation without giving the writer scheduler access

This optional Linux check adds a read-only veto to one local booking.
It takes the same private data, GPU and Docker socket as the fixed
container test. Keep the scheduler credentials in a separate operator
process. The writer never needs a token, a scheduler URL or a command
to run. Keep the outer allocation through a verified exit and handback.

Build the CLI tests with `cargo test --locked -p hearth-cli --lib --no-run`.
The operator launches that test executable with the filter
`a_checked_outer_allocation_can_only_veto_a_single_gpu_trial` and
`--ignored --nocapture --test-threads=1`. Provide private pipes for
standard input and output. Never accept the pin or replies from a job.

Set `HEARTH_TEST_ALLOCATION` to a JSON object pinned independently by
the operator before launch. Use these exact fields.

| Field | Required value |
| --- | --- |
| `authority`, `host`, `account`, `allocation`, `generation` | Local, stable nonzero identifiers, each 64 lowercase hex characters. Change the generation when a slot is reissued, even if its name is reused. |
| `pool` | The independently checked local pool ID from `nvidia.pool`. A scheduler's count cannot identify the board. |
| `gpu_count` | The integer `1`. |
| `begins_ms`, `ends_ms` | UTC Unix milliseconds. Round the beginning up and the end down. The entire local booking must fit inside. |

Use the same typed fields and units on both sides. Convert a numeric
quantity to a single exact representation before deriving a local
identifier. Do not hash an arbitrary JSON encoding or round away
differences in the scheduler's generation.

On each `hearth-allocation` request, read the following 32-character
hex challenge. Query the same authority again. Return one JSON object
on standard input, at most 4,096 bytes including the final newline.
Set `challenge` to that challenge, `active` to a Boolean and `terms`
to the newly observed allocation in the same format. Never echo the
pin as evidence. Refuse incomplete observations. Each response must
arrive within 800 ms of the request and before the previous observation
expires. The [veto](rfcs/0019-reservation-stop.md#14-observing-an-outer-allocation-during-an-isolated-trial)
cannot renew an execution permit.

Run a separate process per `HEARTH_TEST_ALLOCATION_CASE`.

| Case | Operator action and expected result |
| --- | --- |
| `silence` | On `hearth-stop-observing` on standard error, stop responding but keep the input pipe open. Confirm interruption, no result and a verified local return. |
| `withdraw` | Revoke only a [subordinate test allocation](#revoke-a-subordinate-allocation-during-computation) after confirmed GPU activity. Require the original host reservation to stay in force. |
| `expiry` | Keep responding. The shorter local booking must end and be returned before expiry. |
| `complete` | Keep responding through a fresh attempt. Expect one checked result. |

An inactive first reply or a different account must fail before any
container is prepared. Confirm the outer allocation separately after
each case. A silent observer tests loss of visibility. Testing a real
revocation requires a scheduler that will withhold the device until
the original workload has exited.

### Revoke a subordinate allocation during computation

Use the isolated writer and prerequisites above. Keep the host reservation
through every interruption and return. An operator can put a second test
allocator between the host scheduler and the local trial. This tests
[RFC-0019 §1.5](rfcs/0019-reservation-stop.md#15-cancelling-a-subordinate-allocation-while-retaining-the-host).
It never asks the host scheduler to free a busy GPU.

Run the allocator checks without a GPU first:

```sh
python3 -B scripts/trial_slot_test.py
```

Use `scripts/trial_slot.py` only from the trusted operator process.
The worker cannot select this process. Supply one private, persistent
directory for the test pool and a `Parent` bound to the verified host
reservation and its full validity interval. Provision the ledger once.
Open it with `Slot(directory, parent)` on subsequent calls. Use real
integer Unix milliseconds. Never replace the directory on uncertainty.

1. Verify the live parent independently. Call `grant` for a test account
   with an interval strictly inside the parent that covers the full
   local 120-second ticket. Pin the resulting `Grant.encode()` in
   `HEARTH_TEST_ALLOCATION`. Use case `withdraw` with the same private
   observer and single ignored Rust test. Read both authorities after
   every challenge. Use the exact terms and state from `observe`.
   Close the feed on uncertainty. Never turn missing data into a
   matched inactive reply.
2. Bind the exact prepared unit with `bind`. A `hearth-activity <ms>`
   line records corroborated GPU activity. Only the operator decides
   whether to call `withdraw` for that exact grant and unit, passing
   the activity time and decision time. Reopen the ledger. Verify a
   different account is refused and supply the now inactive state in
   the next matching challenge reply. Silence cannot pass this case.
3. Match the `trial Withdraw` record, cancellation and a successful
   process exit. Require the exact engine exit, empty GPU client list
   and local handback. A second account is still blocked. Pass the
   matching `Return` to `retire`. Its trusted confirmation callback
   must check the parent, local evidence, exact unit and host again,
   returning the current time only on success. A failure leaves the
   slot occupied. Never build proof from an untrusted message.
4. Acquire fresh terms for another test account and repeat with
   `complete`. Check that old cancellation and return attempts do
   nothing. Retain all records privately. Reconcile any uncertain
   attempt before leaving the host.

An observation may still be in flight when a successful test exits.
A closed response pipe is neither proof of withdrawal nor a receipt.
Keep the original slot occupied. Reconcile the exact account, grant,
unit, activity and timestamps with the original successful test log.
Check the host allocation, retained unit evidence, local claim and GPU
clients again before retiring the slot. If the process result or any
binding is uncertain, keep the slot blocked.

A timeout from `retire` needs a separate check. Keep the exact
`Parent`, `Grant` and `Return` from the trial. With the same version
of the allocator, read the existing ledger without provisioning it:

```python
confirmed_ms = Slot(directory, parent).confirmed_at(grant, proof)
```

An integer is the original confirmation time for that grant and
return, even if a different grant now occupies the pool. It says
nothing about current availability. An exception or `None` leaves
the outcome unresolved. Keep the parent reserved and reconcile
with the operator. Never reconstruct a missing ledger, substitute
a new return, or test availability by starting another job.

Only a newly provisioned ledger keeps this confirmation history.
Earlier versions cannot use the new ledger. Opening a legacy ledger
keeps its old format and `confirmed_at` cannot recover a receipt
from it. Do not replace an existing ledger during a trial. See
[RFC-0019 §1.5.2](rfcs/0019-reservation-stop.md#152-recovering-a-lost-retirement-reply).

The two accounts belong to this exercise. Their separation supplies
no evidence about uncooperative clients, OS users or a host scheduler
which can reassign a busy slot. Shared intake stays disabled.

### Measure interruption on the same input

Use the prepared private cache on each idle test host. Keep the
Docker socket setting from the container check on Linux. Run only
the command for the host under test. These checks use the same model
revision, first question, four completions and 100-token limit.

On Apple silicon run

```sh
cargo test --locked -p hearth-daemon --lib matching_mlx_calibration_ \
  -- --ignored --nocapture --test-threads=1
```

On Linux with the fixed NVIDIA runtime run

```sh
cargo test --locked -p hearth-daemon --lib a_fixed_container_finishes_and_loses_ \
  -- --ignored --nocapture --test-threads=1
```

Look for one passing test per host. Keep the normal completion and
the drain separate from the nine interruptions. Each round injects
reservation loss during loading, generation and scoring. The third
round also requests an immediate stop. Only a confirmed interruption
with discarded output passes. Measure from the local phase signal
to confirmation. This excludes notification by an external scheduler
and the later reservation return. Record the observed maximum per
host separately. It cannot establish an upper bound for safe reuse.

To keep the nine measurements separate, capture a single successful
test with stdout and stderr in the same private log. Use Python 3.10
or newer. Start with a quiet build so the first nonempty line reads
`running 1 test`. On an idle Apple silicon test machine run

```sh
(
  umask 077
  log=$(mktemp) || exit 1
  printf 'Private log %s\n' "$log"
  cargo test --quiet --locked -p hearth-daemon --lib matching_mlx_calibration_ \
    -- --ignored --nocapture --test-threads=1 >"$log" 2>&1 &&
    python3 scripts/calibration_report.py mlx <"$log"
)
```

For the fixed container test use the Linux command above with
`--quiet` and select `vllm` in the reporting command. Keep each host
and run separate. A malformed or incomplete run produces no report.
Do not concatenate retries.

The report contains integer nanoseconds. It preserves completion,
drain and the three phases of each interruption round. Only the
last round includes an additional emergency stop. The observed
maximum is the longest local interval. `shutdown_bound_ns` stays
null and `eligible` stays false. Keep the original log, any separate
evidence of GPU activity and the operator record outside the repository.

### Observe loss of MLX supervision

Use the same pinned model and a separate log for each test. These
four tests use the first four questions of the original 1,319-row
dataset from `examples/gsm-hard-small.hearth.toml`, with four completions
per question and a 64-token limit. The cross-host calibration above
uses the first question of the 12-row smoke subset, with four completions
and a 100-token limit. Do not pool the results.

The two datasets have different digests. Keep the 12-row subset in
the private worker cache. The first supervision test also fetches
and checks the original dataset if it is missing. Allow for this
download before planning an offline run. Use the private log command
above with the following test filter and report argument.

| Cargo filter | Report argument | Interval |
| --- | --- | --- |
| `mlx_parent_pipe_loss_` | `mlx-input` | Phase marker to reaping after loss of input |
| `mlx_simultaneous_supervisor_` | `mlx-both` | Phase marker to reaping after both losses |
| `an_armed_driver_stops_` | `mlx-parent` | Phase marker to reaping with an unresponsive parent |
| `mlx_clock_stalls_` | `mlx-clock` | Blocked clock read to confirmation |

Each report requires nine measurements in the order emitted by its
test. The clock report also gives the time to reach the blocked read.
Its maximum excludes that earlier interval. Compare measurements
only within one mode.

### Two owned devices split one experiment

For Rust callers of earlier source builds, a single runtime now uses
`OrderRuntime::Single` with the original v1 JSON and signature. For
mixed writers, supply `OrderRuntime::ByOffer` in signed offer order,
never polling order. Pass the signed offer to `Policy::allows`. Use
`Order::sign_for` to check every offer and policy before signing.
The older CLI workflow is unchanged.

This source-only test uses an Apple silicon controller with a local
MLX writer and a Linux machine with a vLLM writer. Prepare each cache
with the GPU smoke test first. Dedicate both test slots to this run.
Use an existing trusted SSH alias with a verified host key. The SSH
user needs permission to use the local test engine. Keep normal intake
off and leave any external reservation in place until exit and handback
are confirmed. No production identity or Guild is used.

Install the same [private pool ID](#identify-a-private-nvidia-pool) as
`nvidia.pool` under both test data directories. The controller pins
the remote pool at enrollment. The Linux writer must independently match
that pool against its own pin and hardware. Never send a GPU UUID to
the other device.

Build from the same revision on each machine. Find the exact
`hearth_cli-…` executable in the output of this command. Optimize
signature verification on both ends so the test exercises the
ordinary 250 ms authorization window. The check includes controller
processing and the private round trip. A slow response closes admission.

```sh
cargo --config 'profile.test.package.curve25519-dalek.opt-level=2' \
  --config 'profile.test.package.sha2.opt-level=2' \
  test --locked -p hearth-cli --lib --no-run
```

On the Mac, set the two test executable paths, the two cache paths and
the end of the dedicated window in Unix seconds. All paths are absolute
on their respective hosts. Allow more than five minutes per invocation.

```sh
python3 -B scripts/paired_writers.py "$HOST" \
  --local-test "$MAC_TEST" --remote-test "$LINUX_TEST" \
  --local-data "$MAC_DATA" --remote-data "$LINUX_DATA" --until "$UNTIL"
```

An enrolled but unselected third device polls first. It must wait.
The approved devices run four shards. The controller withdraws one
permission, checks an empty handback, reopens its store and retries
only the missing shard. Expect four distinct receipts pending audit,
one surrender and zero outstanding holds. The owner still has no
independent auditors. There is no credit, publication or peer traffic.

Run with `--case late` to delay input approval, `--case invalid` to
damage the result before validation or `--case missing` to discard
it. Each of these shorter trials expects a single handback, no receipt
and no remaining hold. A delayed approval must leave no start report.
The other two cases require an actual start.

Only the two named Rust tests exchange messages. Their single-controller
handshake cannot exclude concurrent changes by another operator.
The devices use test reservations. Neither this check nor a booking
service alone establishes physical exclusion, a safe resume after
sleep or a bound on how long an orphan can keep running. The rules for
a shared host are in [RFC-0019](rfcs/0019-reservation-stop.md).
