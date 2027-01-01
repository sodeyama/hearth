# Manage your own workers

This source build adds a private control channel to the home Guild. A
console can see the member's enrolled machines, request that one or all
keep intake closed, and check which machines acknowledged the request.
A worker can report its own state. It cannot submit jobs, see its siblings,
spend credit or act as an independent auditor.

**Managed compute is disabled.** This trial does not grant leases, run
models, interrupt legacy workers or certify process termination. A
running supervisor can report zero available slots. A stopped, stale
or unverified device has unknown capacity.

## One computer for all three roles

One owner can keep a controller, one managed worker and a console in
a single trusted OS account. Leave the default listener and both URLs
on loopback. Keep untrusted assistants in a separate account. In a
fresh directory on a trusted host, create the member identity once.

```sh
hearth keygen --handle github:alice --guild lab.example --out member.key
hearth setup plan --profile solo --role controller,worker,console \
  --set controller.domain=lab.example --set console.identity="$PWD/member.key" \
  --out solo.plan
hearth config diff --profile solo --plan solo.plan --local
```

After reviewing the plan, use `hearth approve --profile solo --plan solo.plan`
if required. Then run `hearth setup apply --profile solo --plan solo.plan`.
Use `solo` everywhere below in place of `control`, `desk` and `north`.

1. Admit the member with the public key printed by `keygen`. Prepare
   the controller and pin the broker key. Review each plan against the
   latest revision. Approval of one change cannot authorize the next.
2. Start the controller in its own terminal. Skip the separate console
   and worker setup plans. Enroll the worker, confirm its proof on the
   console and sync once. Start the worker in another terminal.
3. Run `hearth tui --profile solo --devices`. Tab **4** shows both local
   services and the private device. Closing this terminal leaves the
   other two running. Stopping one role leaves the other intact.

For a disposable run from the checkout, use `cargo build --locked --bins`
and `python3 -B scripts/solo.py`. It uses a temporary directory and a free
loopback port. It starts no model, accepts no job and installs no service.

## Prepare the controller

Use a build that advertises `private_control_version: 1` in the
`data.capabilities` section of `hearth -h --json` on each machine.
Version 0.1.0 predates these commands.

**Back up the stopped Guild data directory before opening it with this
build.** The broker upgrades the database even when device control is
off. Check the [target schema](headless.md#upgrade-recover-or-remove)
first. Brokers limited to older schemas cannot reopen it. Retain the original
broker key and the complete database together. Use a disposable Guild
to try the workflow. Private control binds the registry to the original
home domain and broker public key. Restoring just the database under
a new signing key leaves private control unavailable. Inspect the
controller's `startup_blocked` diagnostic before planning a restart.
Start the intended controller once after an upgrade or partner change
to record the current audience. Stop it before using the signed
application or introduction commands. Keep the original domain even
when the database has no members yet.

Use a [controller profile](setup.md#run-a-local-service) named `control`
below. Existing members can skip admission. For a new Guild, the operator
can admit a first member with the controller stopped. Use the verified
public key from the [member](guild.md#join-as-a-member). Replace
`MEMBER_PUBLIC_KEY` with that key. Keep the private identity on the console.

```sh
hearth config export --profile control --local --format guild-toml --out first.toml
hearthd member add --config first.toml github:alice MEMBER_PUBLIC_KEY
hearthd member list --config first.toml
```

Run these commands on the controller after applying its initial settings
and before enabling device control or login startup. Export refuses to
omit settings that legacy TOML cannot express. Keep `first.toml` private
on that host. Check the domain and resolved data directory before using
it for admission. Never start a second broker from this file. New Unix
Guild directories are private at creation. If an older directory is
shared, inspect its ownership, contents and permissions before using it
for a managed service. Hearth leaves existing permissions intact.

```sh
hearth device broker-key --profile control --json
```

If the new controller never had a broker key, add `--create` once.
Restore a missing existing key from backup. Verify the Guild domain and
public key independently with the owner of each connecting device.
Do not trust a key supplied by the machine you are trying to verify.

```sh
hearth config set --profile control controller.device_control=true --out routes.plan
hearth config diff --profile control --plan routes.plan --local
hearth approve --profile control --plan routes.plan
hearth config apply --profile control --plan routes.plan
hearth service run --profile control --role controller
```

If the controller is already running, use a reviewed [service
restart](setup.md#run-a-local-service). A changed setting has no effect
until then. Serve HTTPS with a trusted certificate between machines.
Keep the broker listener private behind the TLS endpoint. Only literal
loopback addresses may use HTTP for this protocol.

## Enroll a worker

Set up the [member console](setup.md#join-an-existing-guild) on the
owner's computer. Pin the verified broker public key. In the examples,
replace `PUBLIC_KEY`, `FULL_HASH`, `ID`, `GENERATION` and `REQUEST_ID`
with the actual values. Use the same home Guild throughout.

```sh
hearth config set --profile desk console.broker_key=PUBLIC_KEY --out pin.plan
hearth config diff --profile desk --plan pin.plan --local
hearth approve --profile desk --plan pin.plan
hearth config apply --profile desk --plan pin.plan
```

For separate machines, use a different profile store on each worker.
Keep the member identity on the console. When rehearsing two independent
workers on one machine give each its own private `HEARTH_HOME`. A worker
needs no incoming network port. Enrollment creates a device key and a
public proof locally. It does not start a service.

```sh
hearth setup plan --profile north --role worker \
  --set worker.broker=https://broker.example --out north.plan
hearth config diff --profile north --plan north.plan --local
hearth setup apply --profile north --plan north.plan
hearth device enroll --profile north --owner github:alice@lab.example \
  --broker-key PUBLIC_KEY --out north.json --json
```

Carry only `north.json` to the console. It contains identifiers and is
private to the two parties. Compare the full fingerprint with the one
printed by the worker through an independent channel. Review the owner
and destination. Confirm within 15 minutes.

```sh
hearth device confirm --profile desk --request north.json --fingerprint FULL_HASH --json
hearth devices --profile desk --json
```

The console initially reports `never_seen`. On the worker authorize
reporting with a first manual sync. Only confirmed enrollments can
report automatically. Use a new name and proof for a second machine.

```sh
hearth device sync --profile north --json
hearth device status --profile north --json
hearth service run --profile north --role worker
```

Use `hearth doctor --profile north --json` for offline diagnosis.
A running supervisor announces its presence about every 15 seconds.
At 45 seconds the console treats an old observation as stale.
`available_slots` is zero on a fresh closed intake and null otherwise.
`device status` is the last locally saved reply. It can predate a
revocation or a network outage. To add a separate execution identity,
[register a worker for private experiments](managed-assignments.md#register-a-worker-for-private-experiments).
The device stays closed to managed jobs.

Enrollment, confirmation at the first sync and observed revocation
advance the worker profile revision. Discard old plans, review startup
approvals again and issue any needed worker configuration grants again.
A regular report keeps the existing grants and revision.

## Name devices on this console

Run `hearth devices --profile desk --json` and compare each device ID,
generation and fingerprint with the worker you enrolled. You can attach
a private name to make it easier to distinguish them on tab **4**.

```sh
hearth device label --profile desk --owner github:alice@lab.example \
  --device ID --generation GENERATION --name North-1
hearth devices --profile desk --json
hearth tui --profile desk --devices
```

Use up to 12 ASCII letters, digits, hyphens or underscores, starting
with a letter. Names on the list must differ even when ignoring case.
Set another name to rename the same device. Replace `--name North-1`
with `--clear` to remove it.

The command asks the controller for your inventory. It keeps the name on
this console and shows it as `local_name` in the local listing. The
worker's own `worker.label` stays on the worker. Another console and a
replacement enrollment each start unnamed. A name cannot select a target.
Before confirming a stop, check the full ID and generation again. If a
refresh changes the name under an open single-device prompt, select the
intended machine again.

## Verify a stop

In the console run `hearth tui --profile desk --devices` or press **4**
in the connected profile. Check the owner. Use **j** and **k** to
select, **S** for one device or **A** for all, **Y** to send and **Esc**
to cancel. Keep the displayed request ID. **!** requests a [local emergency lock and
worker shutdown](setup.md#stop-the-local-worker-slot). Close the display with **q** without stopping services.

Open a device directly using the full ID from `hearth devices`. Pin its
generation to refuse a replacement. A missing target never selects a
different row. Add `--once` to print only that device on tab 4.

```sh
hearth tui --profile desk --device ID --generation GENERATION
```

For automation, generate and persist a new 128-bit random request ID
as 32 lowercase hex digits before each new stop. Fetch the current
generation with `hearth devices --profile desk --json`.

The CLI and terminal save the owner, profile, broker, request ID and
scope before transmission. Treat a new ID as a new operation. Check
the old one first, especially before using `--all`.

```sh
hearth device stop --profile desk --owner github:alice@lab.example \
  --device ID --generation GENERATION --request-id REQUEST_ID --json
hearth device progress --profile desk --request-id REQUEST_ID --json
```

Use `--all` in place of `--device ID --generation GENERATION` to include
every active generation at the time the broker receives the request,
including disconnected machines. Retrying the same request cannot move
it to new devices. An owner can enroll up to 64 distinct IDs.

| Observation | Interpretation |
| --- | --- |
| No verified reply | Delivery is uncertain. Query progress. Retry only with the same owner, scope and ID. |
| `awaiting_confirmation` | The broker recorded the stop. Inspect each target's `acknowledged` flag. |
| `intake_closed` | All targeted generations reported the saved barrier. `process_termination_verified` remains false. |

Read `stop_counts` for the original target set in a stop reply,
progress or a saved history entry. It is null until the broker confirms
the size of that set. The terminal shows intake and execution separately.
For example, two closed intakes can still mean zero verified exits.

| Field | Meaning |
| --- | --- |
| `total`, `intake_closed` | Targeted generations and their durable intake acknowledgements |
| `execution_confirmed`, `idle` | Verified cessation including verified no-work barriers, and the idle subset |
| `interruption_pending`, `exit_unconfirmed` | Confirmed interruption in progress, and all other missing exit evidence |
| `handback_confirmed` | Verified returns of a bound physical resource |

The control-only protocol carries intake acknowledgements. On that path
all execution outcomes remain unconfirmed. A later revision can advance
the intake count alone. Do not reuse a busy GPU based on this screen.

With a matching source build on both ends, the owner can also check
the [managed queue](managed-assignments.md#inspect-one-stop) for the
same request. This is a live read. It cannot issue or retry a stop.
A worker using only the control protocol still reports no verified
execution outcomes. Keep the device history for offline recovery.

When the controller is unavailable, look up the last saved state on
the same console. The default list contains the last 12 requests and
the ID of the next pending check. Supply an ID for an older operation.
A saved acknowledgement remains tied to the original generation.

```sh
hearth device history --profile desk --json
hearth device history --profile desk --request-id REQUEST_ID --json
```

The live terminal automatically queries pending IDs on reconnect.
A repeated `device stop` on this profile with the same ID and scope
also queries progress. It cannot send a new order. A missing live
answer leaves the original outcome unknown. If the owner decides to
issue another stop, review the current targets and use a new ID.
The `not_sent` error describes the current attempt only. A signed
refusal of a new stop gives `refused`. On `delivery_unconfirmed`,
reconcile the original ID. A local history lookup works without a
network connection and always labels its response `saved`.

If an operation is still unknown after checking the controller, the
owner can silence its local reminder. The original entry remains in
history with `archived: true` and `delivery_unconfirmed`. This does not
withdraw a request, change a device or confirm anything. Query progress
again to recover an operation accepted during the outage. You cannot
archive a known pending stop.

```sh
hearth device archive-unknown --profile desk --owner github:alice@lab.example \
  --request-id REQUEST_ID --json
```

A manual sync saves the outstanding stop and the controller's
signed challenge together with the local intake barrier. A second sync sends
the acknowledgement. The running supervisor performs both steps.
Revocation does not turn an outstanding stop into an acknowledgement.

## Replace a key

Revoke the exact old generation from the console. The operator cannot
transfer the device to another member.

```sh
hearth device revoke --profile desk --owner github:alice@lab.example \
  --device ID --generation GENERATION --json
```

If the old installation is available, sync it to learn the revocation.
Use `device enroll` with `--device ID --generation NEXT_GENERATION` to
prepare a replacement, then verify its new fingerprint and sync as above.
Earlier receipts keep their original targets.

If a pending renewal hides an older request the owner already
confirmed, read the `request_id` from the original public enrollment
file. A successful authenticated sync can restore that pending
request only for the same profile, owner, broker and generation.

```sh
hearth device sync --profile north --request-id ORIGINAL_ENROLLMENT_ID --json
```

If a pending proof was lost, rerun enrollment with a fresh output path
while it is valid. If it expired, check the inventory and attempt a sync
before replacing it. Only after establishing that it was never confirmed,
use `--renew FULL_HASH` with its old fingerprint. A conflicting owner or
destination requires reconciliation with the original registration.

Read the [wire protocol](rfcs/0015-private-devices.md) for trust boundaries
and replay behavior. Configuration grants and [displaying a
single job](private-display.md) do not confer device management authority.

## Rehearse device control on two hosts

Use two machines you control. Check out the same revision on both and
run `cargo build --locked --bins` in each checkout. Use Python 3.10 or
newer and a trusted SSH host alias with a verified host key. The SSH
server must allow reverse forwarding restricted to loopback. Do not
enable public forwarding for this test.

From the first checkout, replace the example alias and absolute path
with those of the second machine.

```sh
python3 -B scripts/paired.py my-worker /home/user/hearth
```

The first machine runs a temporary controller, console and local worker
profile. The second creates a separate worker profile and returns its
public enrollment request over SSH. The test accepts only its own
disposable identities. For a real enrollment, compare fingerprints
independently as described above.

The test stops intake on the second device, interrupts the controller
before acknowledgement, then restarts it and repeats the request. The
first device must keep its original stop revision. A final stop for both
devices must collect two acknowledgements. No GPU job starts. The test
checks acknowledgement of closed intake, not process termination.

## Inspect a four-shard rehearsal

The [owner evidence exercise](rfcs/0018-device-evidence.md) runs only
in a test build. From a source checkout, run it with a single test thread
to keep the two example consoles easy to read.

```sh
cargo test --locked -p hearth-daemon --lib owner_trial:: -- --test-threads=1 --nocapture
```

Look for `Isolated owner trial`. Each row shows a shard, attempt number,
device generation and acceptance state. In the two-worker scenario, follow
the interrupted shard across both attempts. The second worker can take
over after the first grant expires. Reopening the controller must recover
the same job and the original signed records for each attempt.

These tests use disposable state, injected clocks and a fixed CPU task.
Results remain provisional. They leave the ordinary job queue, audit
eligibility and accounts unchanged. They do not exercise physical GPUs,
an external reservation service, or independent operators. The installed
commands cannot start this workload.
