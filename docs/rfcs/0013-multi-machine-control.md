# RFC-0013 — One member, several machines

**Draft for discussion · 2026-12-28 · based on [Hearth v0.1.0](https://github.com/sodeyama/hearth/tree/v0.1.0)**

Local service management implements the role split.
[RFC-0015](0015-private-devices.md) covers a control-only enrollment trial.
[RFC-0018](0018-device-evidence.md) specifies an isolated evidence exercise.
Device-bound leases for real work remain proposals. This RFC amends the proposed
installation rules in [RFC-0009](0009-membership-and-invitations.md)
and the device binding in [RFC-0010](0010-machine-availability.md).
It also requires an extension to the evidence formats assumed in
[RFC-0011](0011-scoped-assignments.md).
No new human participant, credit account or vote is created.

## 1. Deployment

A member wants to close a laptop while two other machines continue to work.
Another member has one Mac. A third belongs to an established Guild and only
needs to submit requests. All three should be able to start with sharing off.

| Role | Lifetime | Authority |
| --- | --- | --- |
| Controller | Always available while the Guild is serving work | The home broker owns the queue, grants, receipt history, audits, settlement, peering and publication. A per-owner registry records devices, permitted observations, desired restrictions and acknowledgements. |
| Worker | Optional persistent service at each provider | Maintains local consent and runs approved work. Its supervisor may be reachable while computation is off. |
| Console | On demand | A member TUI, CLI or future Mac app reads authorized state and requests actions. A read-only view cannot submit a job or enable a device. |

Keep the controller in the existing broker initially. Use one authoritative
writer for a Guild. A member of a compatible Guild needs no personal broker.
A person founding a Guild can host its controller without a GPU. Keep the
operator interface local. A remote member can manage only their own enrolled
machines. Do not expose the operator's CLI, a general shell or a device listener.

Deploy the roles separately or on the same host with separate state, permissions
and service lifetimes. Install, launch, enrollment, publication of capacity,
accepting work and enabling autostart are distinct decisions. The console can
exit without changing the other roles. A sleeping controller host affects its
whole Guild. A sleeping console host affects only roles actually on that host.

## 2. Ownership and enrollment

Keep one controlling member installation for the initial trial. Permit multiple
worker installations under that member. Each worker uses a distinct local key.
Never copy the member's general credential to a worker for managed operation.
The current shared-key CLI remains a legacy path as described in
[RFC-0002 §7](0002-single-guild-broker.md#7-authentication).
A matching hostname, IP address, nickname or possession of a link proves no ownership.

1. A worker generates a device key locally. The owner verifies the intended
   Guild, broker key and device fingerprint independently on both sides.
2. The owner approves one short-lived pairing request for that device. Require
   proof of possession and bind approval to the exact request, member, broker,
   key, permissions, expiry and enrollment generation. Replays return the same
   result. Changed or expired requests cannot create a second registration.
3. A new device is private and off. The local owner sets the envelope of
   allowed work. A remote console may narrow that envelope or stop work.
   Remote start requires prior local permission for this exact scope plus
   a fresh owner decision. A local emergency lock requires a local unlock.
4. Revocation closes intake and invalidates further authority. Preserve
   historical evidence, attempts, holds and all unsettled obligations.
   A replacement key receives a new generation. Never inherit old starts.

The controller authenticates the originating member on each list, detail,
subscription and action. Apply authorization before counting or pagination.
Only the owner sees their full inventory. Operators necessarily process the
minimum routing and audit data. Do not send hostnames, network addresses,
activity, schedules, paths or machine fingerprints to another Guild.
Separate administrative names from audience-scoped aliases. Other participants
see the minimum permitted presence or an aggregate. The worker may operate
without a listing. A device heartbeat is neither a poll nor an auditor offer.

A member can authorize a separate display for one experiment. Bind the grant
to that viewer, job, set of fields and expiry. Use an independently revocable
credential with no management powers. Return authorized aliases and fresh
observations only. Deny access at the broker after revocation or expiry.
This display is distinct from the more limited agent projection in RFC-0012.
A display must never inherit an interactive owner's private key.

## 3. Grants and evidence

Managed workers initiate authenticated, encrypted connections to their home
broker. The broker transports decisions, never arbitrary remote commands.
A fresh grant binds the Guild, member, device generation, job, shard, attempt,
lease, role, approved runtime, limits and current consent revisions. Validate
at the broker and again at the worker before obtaining inputs and before
launch. Check supported primitive, model, memory on one device, local vetoes,
concurrency and expiry. A busy or unavailable device may decline. No client
selects a winner by displaying a row.

An owner may limit generation to specific devices they control. For an
own-devices-only job, enforce both requester membership and the exact finite
set of enrolled devices in the signed scope. Wait if none qualifies. A
replacement enrollment requires a new approval. Selecting another person
under RFC-0011 selects that member only. Their local policy decides which
of their machines may execute. Never silently expand either scope. This
restriction governs generation. Show the separate operator and auditor
audiences before submission.

Track one physical capacity budget per configured local device pool. Begin
with one pool and one slot per managed host. Deduplicate reconnected sessions,
reserve a slot once and enforce member-wide limits across devices in the grant
transaction. A pool that is already reserved by a local scheduler must not be
offered to Hearth as independent capacity. In shared environments require
an exclusive local reservation or decline. Never sum GPU memory across hosts.

The current signed receipt relies on the member key. A device key cannot
simply replace that key. Specify versioned, domain-separated evidence
binding the owner's delegation, device signature and original grant before
allowing managed settlement. Verify both the authorization at grant and the
accepted evidence at delivery. Preserve the proof for later account checks,
even after key rotation. A device cannot request spending, approve its own
audit, administer a Guild or sign for another enrollment. Reject an expired
or revoked grant for a new delivery. Reconcile already saved receipts by
their original identifiers. Never discard a past obligation on revocation.

Every broker that must verify a managed grant, score, receipt or account proof
must explicitly support the evidence version. Do not map the device key into
a legacy member field, silently issue a legacy grant or downgrade to the
`peers` boolean. Until the detailed wire format, conformance fixtures and
independent review exist, restrict new evidence to an isolated test Guild.
Existing unscoped work remains compatible.

Sum active grants against the same member limit. Count a member once for audit eligibility,
across all keys and machines. Apply the identity and Guild exclusions of
[RFC-0008 §4.1](0008-work-between-guilds.md#41-which-shards)
unchanged. A member may generate locally where permitted, but cannot supply
an independent audit of their own result. A device change never clears a
case, attempt history, debt, cooldown or credit cap.

## 4. Stop, outage and recovery

Separate requested intent, last observed execution, freshness and the broker's
lease state. Persist a signed stop with its target, operation ID, action and
revision. A duplicate command returns its existing progress. Refuse an old
start after any stop. A stop supersedes a pending start or finish request.
Prevent concurrent sessions for one generation from each running a grant.

| Operation | Required effect |
| --- | --- |
| Finish current | Close intake, invalidate outstanding polls, return grants not yet started, finish only already running work while authorized. |
| Stop now | Close intake and interrupt the managed runtime. Confirm that the executor and its children have exited. A supervisor may stay up. |
| Stop all mine | Persist an owner-wide stop barrier and the target set including offline enrollments. Close all new grants and track each confirmation separately. |
| Cancel experiment | Restrict that job under its existing rules. Do not stop all machines. |
| Close console | End the view. Leave jobs and standing service policy unchanged. |

Keep a local emergency stop usable without the controller. Persist the local
veto before responding. When a console cannot reach the controller, show an
unsent remote request. When a controller has saved a stop but the worker is
unreachable, report intake closed at the broker and local stop unconfirmed.
Neither a timeout nor an expired lease proves the runtime is gone. An owner
stop barrier survives restarts. Newly paired devices start off. Resuming one
device requires a later explicit decision and never resumes the others.

For a private trial, report presence every 15 seconds with at most 45 seconds
of validity. Separately require a renewable execution authorization with
a proposed maximum lifetime of 60 seconds, also bounded by lease expiry,
local restrictions and external reservation expiry. Use a local monotonic
deadline and do not extend it with duplicates. The worker may finish already
started work within that window. On loss of contact refuse new starts. At
expiry interrupt remaining work and reconcile on reconnect. After restart,
wake or clock uncertainty obtain fresh authority before execution. These
trial bounds do not promise remote stop latency on an unreachable machine.

A lost heartbeat removes capacity only. A lost acknowledgement cannot grant
a second lease. Reconcile pending submissions before reassignment. Do not
replace a live attempt until it is released or expires under the ordinary
rules. Reject late progress from a retired attempt. Persist results, receipt
delivery and settlement separately. Restore the controller from one consistent
checkpoint with outstanding grants and stop barriers. If freshness cannot be
established after a restore, block managed grants pending reconciliation.

## 5. Console and acceptance

Keep the selection rules of [RFC-0012](0012-terminal-and-agents.md).
Generalize the supply view to owned machines. A target selected by the owner
stays selected by its stable identifier. A stale row must not turn into a
different target. A machine summary never reports stale work as currently
running. Show pending stops on all views. Retain separate controls for this
device, one remote device and all owned devices. A tool receives only the
existing restricted job view. No machine inventory or control rights follow
from a job-view grant.

Proposed owner commands are `hearth devices` for the inventory and
`hearth tui --device ID` for a specific enrolled machine. Keep device,
job and review selectors mutually exclusive. Existing CLI invocations retain
their meaning. No command here changes the semantics of `worker --drain`.

Before enabling managed work, pair every refusal with a permitted control.

- Install one, two or all three roles. Close the console during a job. Restart
  the controller and reconnect. There is one committed receipt per attempt.
- Attach two devices to one member. A second member cannot enumerate or
  control them. Reissue a pairing, replay a start, change a key and reuse
  an alias. No stale message restores authority or extra audit votes.
- Race a stop with grant, download, launch, completion and acknowledgement.
  Test a silent device, a controller outage, a lost console connection and
  an unrelated service on the same host. Count unconfirmed stops separately.
- Have a worker overstate capacity, hold a lease, impersonate another
  device or deliver a bad result. Ordinary expiry, independent adjudication
  and bounded exposure still apply. Repeated evidence never earns twice.
- Test an unavailable named owner, a local reservation conflict, a stale
  snapshot and an incompatible broker. No unauthorized fallback occurs.
  A single-host rehearsal cannot establish independent auditing or hardware
  compatibility. Record those trials separately.

## 6. Profile-bound controller process

A controller is the existing broker with its existing database and API.
A managed console, an interactive terminal and an unattended application
remain clients of the broker. They may all exit at once. A server that is
already installed must not depend on a terminal process or a member key.
The first supervisor for a worker can run with intake closed and no GPU.

During the transition keep `hearthd broker --config FILE`. Also allow
`hearth service run --role controller --profile NAME` on a host that has
saved that role. Both use the same serving path, including housekeeping,
deadlines, peer retries and publication checks. When serving, hold an
exclusive lock for the data directory, independent of the chosen port,
until graceful shutdown finishes. Reject a second server without stealing
the lock, terminating a process, erasing a file or modifying the queue.
Local administration may still use the database while the server is active.
Use local storage with reliable file locking. The lock does not elect a
leader across replicated filesystems. Older binaries predate this lock.
Stop those instances before upgrading and back up their state first.

The operator of a private profile can review a lifecycle plan for one role
and profile with `hearth service plan`. Bind every effect to the installation,
profile revision, role, action, prior service generation, executable and
expiry. Apply the same review and replay rules as [RFC-0014](0014-cli-setup.md).
Granting a settings helper permission to edit a poll interval conveys no
power over a process. Starting a controller may expose a listener and may
resume persistent jobs and peer obligations. Never start it as a doctor probe.
A worker supervisor starts closed and has no implicit authority to download
a dataset, install a runtime, accept a grant, claim a GPU or publish a result.

A lifecycle request can be durably saved before an external process has
observed it. Store both the desired action and any acknowledgement. Track the
role, instance and last confirmed profile revision. A process can acknowledge
only its own generation. A missing or stale observation is unknown. A stopped
process is confirmed only by a matching acknowledgement or trustworthy
local lifecycle evidence. Never claim success from an expired heartbeat or
signal a process solely by a saved PID. Preserve the service record after a
failure and leave the profile, queue and keys available for recovery.

Keep the generated service entry limited to a fixed executable and typed
arguments. Use the user's launchd domain on macOS and user units on Linux.
Install, enable on login, start, stop, disable and remove have distinct
effects. Never edit somebody else's unit, kill an unrelated service or use
system-wide privilege. When a user service manager cannot be verified, fail
that operation. Report unsupported effects explicitly. Direct foreground
operation remains available without an operating-system installation.

A stalled process can hold its lock, a delayed request can arrive after a
replacement starts, and an incorrect report can hide a still-running service.
Require a fresh state check before applying the plan. Keep a stale instance
out of automatic replacement until its lock is released. Check contention
on distinct ports, failed startup, a closed console, restart with the same
database, stale stop commands, replay and isolation across profiles.
