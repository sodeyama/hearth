# RFC-0015 — Private device enrollment and stop acknowledgements

**Control-only trial · depends on [RFC-0013](0013-multi-machine-control.md) and [RFC-0014](0014-cli-setup.md)**

A person who already belongs to a Guild can associate several machines
with one member account. A disconnected device is still a possible target
of a stop. A person with a single Mac can try the same protocol over
loopback. The first version carries no assignments, runtime commands,
filesystem access or spending authority.

## 1. Scope and trust

The operator must deliberately enable the registry on a managed controller.
Use the existing operator-created broker signing key. Refuse to activate
without it. Existing brokers and unconfigured profiles offer no control
endpoint. Set `controller.device_control` explicitly, provision `broker.key` as
an independent operator step and pin `console.broker_key`. A worker can use an independent OS account with a private store.
The owner keeps their member credentials on the console. Check the home
Guild's domain and broker public key independently before pairing or
managing any device. Check the device fingerprint independently before
confirming an enrollment.

Only local owner commands may generate a device key, pair it, confirm it,
change its generation or issue a stop. Configuration grants, job readers,
peer brokers and experimental agents gain no such authority. The broker
authorizes every member request inside the transaction for that member.
A suspended member cannot add machines. Keep inspection, revocation and
stops available to the owner. Revocation is permanent for one generation.
Never delete the member's ledger, attempts, debts or past evidence.

There is no positive capacity in this version. The single managed slot
starts closed, stays closed on startup, cannot accept a legacy poll and is
never evidence for an independent audit. The worker's only remote right is
to announce itself to its home controller and acknowledge a closed intake.
Remote starts, new receipt formats, job targeting, device publication and
settlement require their own protocol and review.

## 2. Pairing

1. Configure a worker profile locally with its broker URL. Set the owner
   to a specific pre-admitted member. Generate a fresh device signing key
   on this worker and protect it independently of its preferences. Issue a
   signed pairing document. The file contains no secret and should be
   carried directly to the owner. No connection or listing occurs.
2. Check the fingerprint printed by the worker and the pinned broker key
   at the authorized console. Verify the exact document locally. Post it
   in a signed member request. The controller verifies both signers and
   the target again. Record one generation and its original public proof.
3. Let the worker synchronize using its own key. Only a verified reply
   matching the device and generation activates periodic control reports.
   Keep intake closed even if that acknowledgement is lost. A new start of
   the supervisor may resume confirmed reports. Preparing a profile or
   receiving a pairing file alone must never start them.

For version 1 the signed pairing payload uses the length-prefixed fields
of `SigningPayload` with domain `hearth/device-pair/v1`. Bind, in order,
the Guild domain, canonical owner ID, broker public key, 128-bit random
device ID in lowercase hex, positive generation (u32 big endian), device
public key, fresh 128-bit hex request ID, issue and expiry times (i64 Unix
seconds, big endian) and the fixed scope `control-only`. The fingerprint
is the full SHA-256 of this payload. Use the existing public key format.
Reject unknown versions, unknown fields, other scopes, weak or reused
keys, a changed fingerprint and validity exceeding 15 minutes.

A new device starts at generation 1. Require the same owner, revocation
of the preceding generation, the exact next generation and a new signing
key at replacement. Never accept a device key as a normal member key.
An identical authenticated request retry can read the saved registration
including a later revocation. It can never reopen it. Reject another
document for the same generation. Retain old evidence and never move a
pending start or stop acknowledgement to another generation.

## 3. Transport and visibility

Use HTTPS between machines. Allow HTTP only to literal loopback addresses
for isolated tests. Send no user information in the URL. Use the signed
method, target, timestamp, caller and body of RFC-0002 and verify the
broker's signature over the exact question, status and response bytes as
in RFC-0008. Limit requests to 16 KiB and answers to 256 KiB. Include a fresh request nonce to prevent reuse of an old
answer. No redirects. Bound requests, responses and waiting time. Treat
an unsigned or invalid reply as unconfirmed. Check the expected broker
public key inside every control request.

| Route | Authenticated caller | Allowed operation |
| --- | --- | --- |
| `POST /v1/devices/owner` | Home member | List their own latest generations, confirm, revoke, stop one, stop all, inspect a stop. |
| `POST /v1/devices/report` | `device:ID:GENERATION` | Report closed intake for that exact device and read the current stop requirement. |

A device ID has 32 lowercase hex characters. Only an authenticated owner
can inspect a collection, including the number of devices. Scope queries
before sorting or limiting. Allow at most 64 distinct device IDs per owner across the trial, including
revoked IDs. Key rotation reuses the same ID. Expose no IP
address, hostname, activity pattern, hardware identifier, grant credential,
profile name, personal file path or private local label. Each reference
contains both a device ID and a generation, including stop targets.

Reject a caller ID that conflicts with the signed body. A control report contains the pinned broker key, a strictly increasing
positive u32 sequence for its generation and the last locally persisted stop revision.
An old sequence cannot refresh presence. The controller timestamps a
fresh, validated report at the earlier of signature time and receipt, never
before registration. Reject a new report at or past the freshness boundary. An authenticated replay can recover the current
control reply without moving the timestamp or adding an acknowledgement.
A lost or stale report cannot authorize work. Report approximately every
15 seconds. At 45 seconds, mark presence stale and available slots unknown.
A confirmed current report may indicate zero available slots. A stored
registration with no report has never demonstrated a connection.

## 4. Stops and recovery

Persist a fresh operation ID and the requested one-device generation or
owner-wide scope. At the controller atomically capture active targets,
including disconnected machines, and advance a monotonic owner revision.
An identical retry returns progress for that same target set. Reject a
different use of an existing operation ID. Never apply it to a replacement
generation. A later acknowledged revision also covers prior stops of
the same generation. Include the stop barrier in registration and every
report response. Never accept an acknowledgement above the current fence or for an unrelated stop. Only the requested
generation can report the fence. Zero is the initial revision.

The worker persists the received fence before acknowledging it on a later
signed report. This version can acknowledge **only closed managed intake**.
It has no authorized execution path. There is no evidence of termination
of other processes. The controller can report an acknowledgement count
and the outstanding targets. A missing reply, worker restart, lost
connection, stale presence or revocation cannot substitute for an
acknowledgement. If the owner cannot reach the controller, delivery of
the stop itself is unconfirmed. Query the original request ID before
retrying. Never infer that a disconnected device is idle.

For example, an owner stops both devices at revision 9. Device A first
reports revision 7, saves 9, then reports 9. The answer is one of two
acknowledgements until B reconnects, saves and confirms 9. Another member
who names either target learns no private status. Neither a worker nor a
settings agent can issue a stop to a sibling.

## 5. Tests and limits

Exercise two generations, two devices, an unrelated member and an
impersonator. Mutate the owner, broker, generation, expiry, proof, key,
scope and target independently. Replay a request and a report around
revocation. Test a disappearing acknowledgement, stale presence, a
controller restart and a stop issued while one worker is disconnected.
Check the journal after idempotent retries. A silent device contributes no
capacity or audit independence. A false report cannot grant credit, expose
another member, move a fence backwards or affect an unrelated service.

Opening the broker database applies schema 25 even with control disabled.
It adds per-generation enrollment records, operation receipts and frozen
targets. It leaves balances alone. Back up the complete stopped data
directory before upgrading. An older binary cannot reopen this schema.

Keep the controller trial opt-in. Test it on disposable Guilds. A separate
review of device grants, process termination, evidence and suspension
semantics is required before attaching a real managed runtime.

## 6. Recovery and time at the private controller

Require matching builds for this unreleased control protocol. This
clarifies the records in §§2–4. It leaves published member, job and
peer routes unchanged. Use schema 27 after the display registry in
[RFC-0016](0016-private-display.md). A stopped backup must include the
database and the matching key before the upgrade.

Bind the private registry to the original home domain and controller
public key on first use. Reject an inconsistent existing registry.
Restoring the database under a different pin must not transfer
authority to the replacement. Check administrator operations that use
a separate process too. Never enroll a device or a display with the key
of a worker of another Guild during an active lease or after a signed
receipt. A foreign key claim without evidence must lapse.

Give all four private routes the same 16 KiB limit and a bounded time
to receive the body before looking up a private ID. Apply admission,
freshness and grant windows using the clock sampled after acquiring the
writer. Never mark a future report as fresh. Include the controller's
observation time in its signed owner answer. Estimate age conservatively
using that observation plus elapsed time since sending the request. Do not
let a slow console clock extend the lifetime of an observation. For a
display use the shorter of the local and controller time remaining and
discard any observation that expired during the request. Reserve all
unrevoked grants that have yet to expire against the display count,
including grants issued ahead of a regressed clock.

### Acknowledge the actual stop

For each accepted HTTP stop keep its original member signature, signing
public key, path with nonce, signed timestamp in milliseconds, and exact
body alongside the frozen targets. Never replace that proof on retries.
Retain the digest of the last accepted report per generation as well.
A duplicate of a refused report must not recover another request's answer,
even if both used the same sequence and claimed the same revision.

A sequence number is predictable. Require evidence that a device saw
the stop before advancing its acknowledgement. On a report, issue a
controller-signed challenge for the latest nonzero stop revision of this
exact generation. Use the `hearth/device-stop/v1` signing domain followed
by the home domain, owner, controller key, target ID, generation,
registration fingerprint, stop revision and original request ID. Encode
generation and revision as unsigned four-byte big-endian integers.
Use ordinary length-prefixed fields. The challenge is private to the
authenticated reporting channel. An unchanged acknowledgement cannot
advance the fence.

Persist the challenge, apply the corresponding local stop at most once
and echo the challenge in the next signed device report. Verify it for
the exact newly acknowledged revision, including when a later stop
arrived meanwhile. A missing or invalid challenge never advances the
acknowledgement. No challenge is required for revision zero. Only the
latest accepted report may recover the current response on replay.
An older sequence never changes freshness or receives a new challenge.
A revoked generation can still receive a signed revocation notice on
an older sequence. This notice does not acknowledge any stop.
A failed acknowledgement does not reopen intake. Reconcile a saved
revision without a challenge by reporting the last confirmed revision
and obtaining a fresh response before advancing.

### Recover at the console

Before sending a stop, the owner client records its request ID, home
domain and controller pin, member identity, profile, destination and
scope privately. Reuse of an ID for a different action or target fails.
A transport error leaves the outcome unknown. Query the original
operation on the same authority to reconcile it. Never turn an uncertain
owner-wide stop into a new command automatically. Preserve its frozen
generations even after revocation or replacement.

Expose the original ID and state for a terminal restart. A failure to
reach the broker cannot erase a saved acknowledgement. Never derive
the outcome of a historical operation solely from the latest inventory.
A different installation, member, broker, settings grant or display
must not inherit these operations. A read-only view cannot issue stops.
A pending renewal of an expired pairing cannot destroy the older
proof or prevent recovery if the earlier request was confirmed.

### Lost replies during an upgrade

A worker holding a saved stop without the new challenge may send a
signed report with `recover=true`, a new sequence, its last confirmed
revision and no challenge. Require a nonzero outstanding stop and a
reported revision at most equal to the one already acknowledged at
the controller. This report never advances or reduces acknowledgement.
It recovers the challenge for the latest stop, even after an earlier
acknowledgement reached the controller but its reply got lost. The next
normal report can advance the stored revision. Keep ordinary reports
strictly monotone. Repair missing challenge storage without applying
an already enforced intake barrier again.

### Disconnected owner actions

The same stop ID on one console always queries progress after its
first attempt. A signed refusal of a progress query does not establish
that the original stop failed. An owner may explicitly archive the
local reminder for a delivery whose outcome is unknown. Keep the
original ID, state and scope. This action has no controller effect.
An observed stop cannot be archived. Querying a previously unknown
operation can recover it later and make it pending again. To send
another command, review current devices and choose a new ID.

Bind the exact requested scope to every signed stop and progress
response. The owner journal must compare this scope with the original
intent, even for a target set with a single device. Never import the
progress of a refused request into that journal entry. A request ID
can collide with one chosen on another console.

## 7. Local names on the owner's console

An owner may attach a short name to a verified device in the private
console. Use the same authenticated inventory query as for an ordinary
list. The name is owner metadata. Store it only in that console's private
database, scoped to the installation, profile, member, broker endpoint
and pinned broker key. Match the exact device ID, generation and pairing
fingerprint. A new generation starts unnamed. Never copy a worker's
local label, derive a name from its address, or transmit console names
to a controller, helper, display or peer.

Require the expected owner, full device ID and generation for a change.
Only label a current, unrevoked enrollment. Permit removal of a label
from the same enrollment. Use a leading ASCII letter and up to eleven
more ASCII letters, digits, hyphens or underscores. Refuse ambiguous
names ignoring ASCII case within a visible inventory. Names are optional.
Never accept a name as a target, credential or authorization. Keep the
full ID and generation in the stop confirmation. If a refresh shows a
different name for the selected device, cancel its pending confirmation.
An unreadable local name must not prevent an owner from requesting a stop
by the original identifiers.
