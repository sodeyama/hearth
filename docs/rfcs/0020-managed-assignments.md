# RFC-0020 — Signed assignments to a member's machines

**Proposal.** Extends [RFC-0013](0013-multi-machine-control.md),
[RFC-0011](0011-scoped-assignments.md) and
[RFC-0019](0019-reservation-stop.md). The fixed CPU exercise in
[RFC-0018](0018-device-evidence.md) has no production authority.
Keep managed intake off until the whole path is verified.

## 1. Two decisions

The requester signs the exact manifest with the existing manifest
payload and derives the job ID under RFC-0002. Use the distinct
`hearth/v1alpha2` format and enforce all RFC-0011 rules including the
explicit writer list, likelihood audit, disclosure and publication.
Require a named local requester as the only writer and no external scoring
Guild for an own-machines job. A provider then decides which local
devices, if any, may perform this particular work. The requester cannot
name someone else's machine. Never translate a scope into `peers`,
put a scoped job on an old listing or issue a legacy lease for it.

For own-machine generation, requester, provider and sole named writer
are the same home, handle and key. Require a private scope commitment
in the signed assignment. Hash a `hearth/managed/scope/v1` payload
with a private random 128-bit salt, home domain and controller key,
member ID and key, device count, then device ID, generation, pairing
digest and execution key per device sorted by ID. Reveal the preimage
only to that owner, selected workers and home controller. A changed
set requires a new manifest and job. Independent scorers use their own
orders. In `scheduling.assignment`, use `mode = "named"` and
`device_scope` for this digest. Verify the signed manifest itself, its
exact-byte digest and job ID, and compare the recomputed scope with that
field on every generation assignment. A valid new order alone cannot
replace that decision. A score assignment does not receive a writer's
salt or any writer machine details. For each job, provider and role,
serialize a single current
order generation, initially one. Replacement increments it by one and
requires all prior grants reconciled. Retain retired order IDs and
reject replays as new authority. Do not reset limits or history.

The provider verifies the home domain and broker key, active account,
registration, pairing fingerprint, worker generation and execution
fingerprint independently. Keep the member key on the console. Each
device proves possession of a separate execution key. Check role
collisions against member, broker, control, other device and execution
keys, viewer, peer and retained historical keys in both directions in
the registration transaction and again on use. A valid signature
does not by itself establish enrollment. Keep the original witnesses.

Require explicit, initially empty local permission for requester identity,
Guild, role, primitive, runtime digest, model revision, time window,
physical pool, memory and slot limits. Apply the strictest of job, owner,
operator, local and reservation constraints. Replacing a device, key or
consent invalidates its old authority. Choosing another person, spending
more or widening visibility requires the requester's fresh approval.
The TUI displays these separate decisions and audit audiences before
signing. Agent drafts and display credentials can do neither.

### 1.1 Local enrollment and consent

Extend the private device registry without changing the RFC-0015
control-only pairing. Use the existing enrolled pairing document and
the home broker's own registration row. Require an exact live account
and generation on the controller. An expired pairing document is valid
as historical evidence only if current at the original registration.
An ordinary stop is not consent. Provision the physical pool and host
key independently on the controller and host. Compare them before
registration and use. Do not learn a host key from an offer.

Use the encoding in §2. The host fields in order are the fields of
RFC-0019 §4.1 item 1, through the worker instance ID. Retain the
following records privately with their original signatures.

| TYPE | Signer | Fields |
| --- | --- | --- |
| `binding` | Execution key | Host fields, control key, enrollment ID, issued, expires |
| `enrollment` | Owner member | Binding reference, issued |
| `policy` | Unsigned commitment | Host fields, requester domain, requesting broker key, requester ID, requester key, role, primitive, runtime, model digest, memory in GiB, slots, consent revision, local barrier, remote stop revision, begins, ends |

The enrollment challenge lasts at most 15 minutes. Confirm the binding
while current and under the same local locks as the registration.
Record a single binding for a generation and instance. Require a fresh
generation, new execution key and confirmation to replace it. Keep
all historic execution keys unavailable for other roles. Keep a host
key permanently pinned to its pool. Registration never enables intake.
One requester's account, role, primitive, pinned runtime and model
commitment per local permission. Initially none. Use the exact RFC-0001
primitive strings. Require one physical slot and a positive memory limit.
Bind the hash of these policy bytes to a fresh execution-key offer.
The owner order must cover every such offer. Enforce the local decision
separately on the worker. A member signature from an earlier job or a
proposal from a setup agent cannot stand in for either decision.

Keep an immutable offer for each accepted consent revision and device.
Replacement advances that revision and never lowers either barrier.
The controller and worker must both know the latest revision. A local
withdrawal closes intake immediately. A new version cannot silently
revive work stopped by an older barrier. Reject new claims with a
listing older than 45 seconds, any outstanding stop or a policy,
account or reservation inconsistent with the exact assignment.

## 2. Versioned evidence

Use strict UTF-8 JSON objects with required, unique fields, no extras and
a 16 KiB bound per signed record. The envelope is `version` (integer 1),
`body` and `signature`. Use Hearth's `SigningPayload` and Ed25519
helpers. The domain field is `hearth/managed/TYPE/v1`. The following
fields go in order, one length-prefixed field each. Use UTF-8 text,
unsigned big-endian 32-bit integers for counts, generations, revisions,
sequence, attempts and indexes, and signed big-endian 64-bit Unix
milliseconds for times. Roles are the literal strings `generate` and
`score`. IDs are random 128-bit lowercase hex except the derived job ID.
References are lowercase SHA-256 hex of the signing payload. Verify the
original signatures and authority of every referenced record. Never sign
a reserialized JSON value in place of a specified payload.

| TYPE | Signer | Fields |
| --- | --- | --- |
| `offer` | Device execution key | Home domain, controller key, member ID, member key, device ID, generation, pairing digest, execution key, instance ID, local barrier, remote stop revision, consent revision, policy digest, offer ID, issued, expires |
| `order` | Provider member | Home domain, controller key, provider ID, provider key, requesting domain, requesting broker key, requester ID, requester key, job ID, manifest digest, role, runtime, limit, order generation, order ID, issued, expires, count, sorted offer references |
| `grant` | Home controller | Order reference, selected offer reference, lease ID, shard index, attempt, task digest, reservation commitment, issued, expires |
| `permit` | Home controller | Grant reference, sequence, predecessor reference, issued, expires |
| `event` | Execution key | Grant reference, sequence, previous event reference (initially grant), applied permit reference, kind, stop ID or empty field, local barrier, remote stop revision, result digest or empty field, observed |
| `delivery` | Execution key | Grant reference, final event reference, last applied permit reference, role, result digest, result byte count, issued |
| `accepted` | Home controller | Grant reference, last permit reference, delivery reference, acceptance time |

A member ID includes its Guild. Validate names, nonzero generations,
unique IDs and canonical keys as in RFC-0018. Require one through 32
distinct offers, ordered by device ID, and a positive concurrent limit
no larger than their count. The entire list, including the references
of unselected offers, is covered by the provider's signature. Require
one controller, owner and runtime policy compatible with every offer.

For a private generation order that mixes the two fixed runtimes, the
owner may instead sign a runtime per offer. Use an array in the order's
`runtime` field and the distinct domain `hearth/managed/order/v2`.
Replace the one runtime field in the signing payload above with a
big-endian u32 count and that many individual runtime fields. Keep the
remaining fields, including the ordered offer references, unchanged.
Match runtime and offer at the same index, in device ID order. Require
exactly one choice per offer, at least two distinct choices and at most
32 entries. Each must be a pinned runtime from the signed manifest and
approved by the Guild. Never use this form for a score or a peer bid.

This is an exception to §2's use of the v1 signing domain. The
outer document version stays 1. The single string form retains its
exact v1 bytes and meaning. Never
fall back from a vector to a single choice or infer a missing mapping.
When signing, installing and reloading an order, verify each selected
runtime against that offer's committed local policy. Resolve the task's
runtime using the exact granted offer. Check it again on the worker
against the policy, signature and task and on every receipt path.
Resolve the position by the unique signed offer reference, never by
arrival order, list membership alone or hardware name. For a replay,
verify the exact archived order, policy, offer, task and result against
the original receipt. Do not require new permission, local dataset
access or a still-current order for a byte-identical replay.
Changing a device's runtime needs a consent revision, a fresh offer
and a new signed order under §1. Neither form
changes the job, scope, concurrency limit, shard history, requirements
for likelihood audits or number of independent members.

The manifest digest covers the original signed TOML bytes. The policy
digest covers the exact immutable provider-approved local policy bytes.
Re-evaluate the policy on the worker. The reservation commitment covers
a unique opaque local ticket tied to the RFC-0019 binding, invisible
outside the home Guild. A task digest hashes `hearth/managed/task/v1`
with job ID, manifest digest, shard index, role, random opaque slot ID,
item start and exclusive end, runtime,
dataset and model digests, maximum output bytes, result rules version,
audit method, pricing revision, quoted NCU, writer output digest (empty
for writing), sample count and ordered sample indexes. Require the
approved price and existing 64 MiB output maximum or lower. A result
digest hashes `hearth/managed/result/v1` with task digest, role, exact
output bytes (empty for scoring), metric count and sorted metric name
and value pairs, score count, then index and both score components
(temperature, foreign) per sample in task order. Use big-endian finite
binary64 for prices and values. Reject repeated names or positions.
Use the workload dataset SHA-256 and hash `hearth/managed/model/v1`
with the exact model URI and model revision for the model commitment.
Pricing revision one uses the existing generation and scoring prices.
Check the manifest item range, runtime, role and price for that shard.
Only the controller maps the slot ID to generation round and score
ordinal. A writing task has zero sample positions. Draw positions after
acceptance of the output and use the same ordered sample for all scorers.
As in RFC-0006, sort positions in strictly increasing completion index
order after drawing. For example, `[0, 3]` can be a sample but `[3, 0]`
and `[0, 0]` cannot. Verify against the actual writer output as well.
Result byte count is the length of this payload. Require
the independently approved task and typed result schema. A digest alone
cannot authorize a program, select inputs or validate a score.

## 3. Allocation and execution

Start with owner-only work in an isolated Guild. Offer and order last at
most 15 minutes. The order fits every selected offer. The grant fits the
order and reservation. Use the order expiry as the execution deadline,
separate from the post-completion publication deadline. Intervals are
half open. Preserve
the original lease cap. The initial permit has sequence one, its
predecessor is the grant reference and its issue equals grant issue.
Later permits increment the sequence by one, name the preceding permit,
advance issue time inside the previous interval and never outlive the
grant. Each permit lasts at most 60 seconds. Issue one successor per
predecessor. The worker serializes application with its guard and final
completion. Only a permit applied before the previous cutoff can extend
execution. A lost response leaves the old permit in force. Reconcile
the worker's recorded chain, never append an unapplied permit on retry.

The local guard durably orders events starting at one. Record `claim`
before launch, `started` on actual start, `renewed` on each applied
successor and `finished` only after verified uninterrupted exit with
the result digest. Use `no_start` for a proved refusal and
`interrupted` for a veto, never as proof of exit. A normal `released`
follows `finished` only after the matched local handback. Only those
last two events carry the same completed digest. Require the guard's exact signed
sequence and the local arbiter's matched release evidence. Never infer
physical release from a result. Other or uncertain endings cannot
submit. A handback after the frozen permit expires can clear quarantine
but cannot permit a first delivery.

Check 45-second presence only at poll and start. A later listing lapse
does not invalidate the signed execution record. Serialize `intake`,
`finish` and `emergency` in the event chain with their original stop
ID and current barriers, verified against the durable stop proofs.
Sequence decides ties within a millisecond. Stop before start refuses
launch. Freeze the applied permit at the barrier, disallow subsequent
renewals and apply the RFC-0019 finish exception to first acceptance.
An emergency supersedes that exception. Other events use an empty stop
ID and repeat the current barriers.
Apply at most 32 permits per grant, counting the first. Allow at most 32
stop observations in a result chain. Stop renewing or decline submission
when these bounds are reached. A delivered chain contains one claim, one
start, each renewal and stop in actual order, one finish and one release.
The verifier must independently recover each stop from the durable
decision log for that attempt. Require an exact one-to-one match of ID,
sequence, mode, observed time and resulting barriers. A local stop
advances the local barrier. A remote stop advances the remote revision.
Neither may regress. Refuse a first result with a stop before start,
an emergency, any unknown stop, any renewal after the first stop, or a
newer veto in the controller transaction. An unconfirmed release cannot
be repaired by a valid event signature. RFC-0019 §4.1 concerns the
owner's stop display and gives no authority for acceptance.

The home controller verifies the writer's private chain. An independent
scorer sees its own assignment, required manifest, writer output,
digest and positions, never the writer's local policy or device proofs.

For poll, claim, renewal, release, delivery and lookup bind the intended
home, caller, route, exact body, request ID and signing time as in
RFC-0002 and RFC-0008. Authenticate each answer against that request
and the pinned controller, including empty and negative results.
Commit the first disposition, even a refusal, before responding.
A copy arriving first or losing its response cannot change it.
Replays require the original role key. Unknown outcomes require
reconciliation. Never follow a redirect or downgrade.

1. A worker polls its pinned home broker. A listing or heartbeat makes no
   assignment. Revalidate the signed job, membership, active consent,
   reservation and current stop barriers. Apply RFC-0011 and RFC-0008
   first. Preserve queue order among eligible jobs. If the named target
   cannot run, wait. Automatic mode may use only the signed set.
2. In one transaction lock an eligible shard, the physical slot and one
   member-wide concurrency unit, including outstanding legacy and peer
   work. Deduplicate retries by immutable request ID and digest. A
   concurrent poll cannot win the same slot or shard. Persist the next
   attempt number, grant and first permit before replying. Keep one
   active attempt per logical slot (job, shard, generation round, role,
   sequential score ordinal). Apply RFC-0006 sequencing. A later round
   needs a recorded adverse verdict, never just another physical slot.
3. The worker verifies the entire assignment before input access and
   under the local launch lock, against trusted local state. The latest
   required stop revision must equal the locally acknowledged and offered
   revision. Persist a single claim before spawn. Apply RFC-0019
   independently of the network. An unstarted, retired or interrupted
   attempt cannot start again. A grant is not proof of execution.
4. Store completed result bytes and delivery in a durable outbox. On first
   acceptance check the full chain, exact live attempt, frozen permit,
   consent, stop and completed reservation evidence again. A normal
   handback is distinct from a lost reservation. Check RFC-0019 vetoes
   in the same transaction. Require first delivery before the frozen
   permit expires. Bound byte counts before
   reading, verify the digest, parse the expected schema and run existing
   output and score checks. Reject extra, truncated or nonfinite values.
   Save result and signed acknowledgement atomically once per logical slot.
   Repeating that exact delivery returns the saved acknowledgement even
   after expiry or revocation. An unrelated or altered delivery cannot.
5. On restart reconcile saved deliveries, exits and grants before
   reassignment. A silent provider can delay a shard. Normal handback
   frees physical capacity only. Keep the logical attempt open until
   acceptance, a committed explicit surrender without a result, or
   frozen expiry and reconciliation. For interruption or refusal verify
   exit or no-start and handback separately. Exclude any accepted result,
   fence the old attempt and reconcile uncertain outcomes before retry.
   Never overlap authority or reoffer an
   unconfirmed pool. Preserve prior attempts, debts and cooldowns for
   the person. An incomplete upload confers no credit.

### 3.1 Isolated owner queue

The first controller adapter is in-process, with signed inputs and no
public route. Keep managed GPU submission and accounting off. Only
the isolated acceptance test in §3.5 can exercise this path with
the local GPU. Test
with the same role checks and bounded envelopes used at a future
transport boundary. Persist the original manifest bytes, signature,
single owner, salt, order and all offers. Keep this queue private to the
home controller. It cannot write legacy listings, leases or results.
Each ordered shard starts at generation round one with a unique opaque
writing slot. Keep an immutable job sequence. Consider the oldest
eligible job and its first available shard. A poll for an exact offer
can only receive work covered by that offer. Return a durable empty
answer when nothing matches. A new offer and order can be considered
after the prior grants are reconciled. Reuse the unfinished slots.

For the isolated poll use these additional records under §2. Require
nonempty random request IDs and a fresh private ticket for each new
reservation. Use the existing ordering of host fields from §1.1.

| TYPE | Signer | Fields |
| --- | --- | --- |
| `hold` | Pinned host enforcer | Host fields, offer reference, reservation commitment, positive fencing epoch (signed 64-bit big-endian), available GiB, issued, expires |
| `poll` | Execution key | Home domain, controller key, device ID, generation, offer reference, hold reference, literal route `managed/poll`, request ID, issued |
| `allocation` | Controller | Poll reference, outcome, grant reference or empty, first permit reference or empty, decided |

The poll is paired with the exact signed hold. Verify both signatures
using trusted registration keys. The reservation commitment is
opaque and unique. The enforcer retains the private ticket and all
RFC-0019 evidence. The controller rejects a stale epoch or repeated
commitment, including after a terminal attempt. A rejected or empty
poll cannot turn into a grant on replay. The worker remains responsible
for returning an unused hold. Require an unexpired hold, the full
per-device memory requirement, a current offer and active enrollment,
and apply the smallest of the job, host, consent and operator limits.

Use outcomes `granted`, `waiting` or `refused`. Only a grant includes
the two references. Acceptance can close a slot while the physical
pool is still occupied. Continue counting the pool and the member
limit until the original enforcer confirms handback. An expired permit
or accepted result alone cannot release capacity.

Check signature, route and identity before looking
up the disposition. Key the durable copy by execution key and request
ID and check the exact poll reference. An altered body with the same ID
cannot create or replace an outcome. Reject a first request outside
the existing RPC clock window or signed in the future. Return exactly
the original disposition for a verified duplicate regardless of expiry.
There is no new authority to launch on replay. Verify the grant, the
selected order, the actual inputs, the permit and current worker state
independently, even with a valid disposition.

### 3.2 Private launch check

Bind each private RFC-0019 ticket to the same host that signed the
hold. Use the raw 32-byte controller-independent host public key as
the enforcer fingerprint and the decoded 32-byte pool ID. The holder
has the decoded device and instance IDs, the generation, and the raw
SHA-256 of a signing payload under `hearth/managed/holder/v1` containing
the four owner account fields from the offer.

The reservation commitment is the lowercase SHA-256 of a signing
payload under `hearth/managed/reservation/v1`. Append the raw pool ID,
raw enforcer, access (`dedicated` or `shared`), empty bytes for a
dedicated pool or the raw 32-byte arbiter for a shared pool, raw owner
fingerprint, raw device ID, generation, raw instance ID, private
16-byte ticket, epoch, begins and ends. Use §2 integer encodings.
The ticket is unique and random. Do not send it. The signed hold
must name that commitment and epoch and fit inside that interval.
Bind the local attempt to the raw grant reference.

Verify the disposition, exact local policy and historical enrollment
against a current authoritative snapshot before making any inputs
available. Check the installed fixed runtime, free single-device
memory, presence and both barriers. Use the earliest possible time for
issue checks, the latest for deadlines, and the guard's own monotonic
clock across preparation. Repeat using the current snapshot at the
local start boundary. Require the same live controller connection and
guard, and serialize a stop or withdrawal with that final check and
start. A cached positive answer cannot substitute for a live check.
Require a recorded inert unit tied to the same attempt and a durable
claim before launch. An unknown outcome retains the unit and pool.

The isolated adapter may use a local test authority and an inert
execution backend. Do not enable public intake or assume that an
ordinary user-space guard can contain a late or orphaned launch.

### 3.3 Terminal evidence for the isolated queue

Use these two records under §2. Every reference is to this attempt.
The host evaluates the actual exit and return under RFC-0019. The
execution signer cannot attest to its own physical release.

| TYPE | Signer | Fields |
| --- | --- | --- |
| `return` | Enrolled host enforcer | Grant reference, reservation commitment, immutable unit fingerprint or empty, ending, result commitment or empty, exit proof fingerprint, handback confirmation fingerprint, observed |
| `surrender` | Execution key | Grant reference, return reference, issued |

All nonempty fingerprints are nonzero lowercase SHA-256 hex strings.
Use `finished` only for a verified uninterrupted exit. It requires
the unit and the completed result commitment. The return observation
falls between the matching `finished` and `released` events, inclusive.
Use `interrupted` for a started unit with an unsuccessful or vetoed
exit, or `no_start` if the host has fenced every delayed start and
verified no execution. Both have an empty result. Only `no_start` may
omit the unit. An unknown exit has no return record. An inaccessible
enforcer, mismatched ticket or inconsistent record keeps the hold.

The first isolated path uses just the initial permit. Accept a
writing result only with the exact four signed events, a finished
return and the exact delivery. Support uninterrupted work first.
Without durable stop proofs refuse first acceptance after a stop.
Derive verifier answers from the broker's own checked dataset. A
worker cannot supply answer labels. Commit the checked bytes, metrics,
audit draw, terminal evidence and signed acknowledgement in one
transaction. The next state is waiting for independent audit.
Never treat a structural check or an owner as an independent score.
Credit remains unchanged. A new acceptance must still meet every
deadline.

For this queue the delivery reference in §2 `accepted` covers the
whole submission. Use the lowercase SHA-256 of a signing payload under
`hearth/managed/returned-delivery/v1` with the §2 delivery reference
then the §3.3 return reference. The delivery already commits to all
four event bodies through their chain. A receipt for a delivery alone
cannot acknowledge a return, even with the same grant and result.

Stage the original plan, policy, request, disposition, terminal proof,
output and metrics together on the host before the first send. Retain
one immutable set per grant. After restart verify the signatures,
local handback and result commitment again using this set. Replay
exact deliveries and recover the original receipt even after expiry,
without external inputs, new signing, or the provider staying online.
This check cannot create a fresh verified result or authorize another
run. Never submit a changed return to resolve an uncertain reply.

To reopen an unfinished slot, require a matching host return and
either an explicit signed surrender at or after that return, or
reconciliation at or after permit expiry. Do not reopen a completed
but unsubmitted result on a timeout without an explicit surrender.
Keep capacity reserved until the controller commits reconciliation.
Check both per-member and total failure limits. Retain the previous
lease, return and decision. Neither a late delivery nor a replay may
replace a decision. A retry increments the attempt and uses a new
fenced reservation, lease and signatures.

#### 3.3.1 Reusing an unfinished slot

An open slot is a candidate. Before granting it under §3.1, compare
the slot's attempt number with its recorded history in the same
transaction. Require a contiguous sequence starting at one, empty for
a first grant. No attempt may still be held or accepted. Reject a
slot with a receipt. Each grant must follow or coincide with the
controller's recording of the preceding return. A new decision or
observation cannot predate any of these returns, even after restart
or clock rollback.

For each prior attempt recover the assignment under its original
order. Recheck the host's return and any recorded start as for first
reconciliation. For a surrender require the execution signature over
that same return. For expiry require an unfinished attempt and a
reconciliation time at or after the original permit deadline. Check
these conditions at the recorded return time. Keep the stricter
never-started rule in §§10–11.

Before replacing an order, require all its attempts to have been
reconciled, including those on other slots. Retire it and install its
successor together at or after the last recorded return. Replacement
does not erase earlier attempts or their failure counts.

Apply the same checks before showing a waiting, retry or exhausted
row on an owner's page. A missing or inconsistent history is a
storage error. Fail the read or roll back the whole new poll,
including its provisional fence. Leave prior decisions intact.
A repeated poll still returns its original disposition. Neither a
page nor a replay authorizes a launch.

### 3.4 Private preview and observation

An owner can review an unsigned local template. Use the exact §1
format with one literal `"@owner_devices@"` in the device scope
field. Replace it once with the quoted commitment to the explicitly
selected set. Require the placeholder in that field before replacing
it. Parse and validate the final bytes using the same rules as a
signed job. Preview cannot approve or sign a job,
enqueue work, contact a worker or change consent.

Use a private inventory file with a pinned local account, one fresh
128-bit salt per draft, observed time and the enrolled devices in
device ID order. No wildcard or implicit selection. A console can
toggle a single specific generation or several. Show the mode, exact
targets, identity and controller, pinned inputs, runtime, memory,
job ID, manifest digest, publication terms, and who can see work.
Show writing and two-score likelihood estimates for every shard
including the partial last shard. Mention extra scores, unknown bond
and limits separately. This queue posts zero NCU. A preview proves
neither enrollment nor availability. The actual path must repeat all
authorization checks.

An execution key can report its signed claim and start as one ordered
prefix of the four events in §3.3. A first standalone report requires
a live, held assignment. Check the same device's 45-second presence
and the permit at the report decision and final write check. A stale
standalone report cannot establish a start.

An accepted §3.3 delivery already proves its entire prefix. Record
that prefix with the acceptance time if missing, even if presence
has since lapsed. Do not require presence again for a finished result.
The first stored time wins. When reading an older acceptance without
a separate report, recover the same signed pair from that lease's
verified receipt and delivery at the original acceptance time. No
replay or schema change can move that observation forward. Reject
an accepted row without start evidence. Verify the signed events and
their agreement with the stored times before returning them.

Bind both events, predecessor, permit, owner, worker
and barriers. Store one immutable pair per lease. Never synthesize a
start from a poll. Duplicate observations cannot refresh the clock,
alter the first pair, contradict a return or transfer to another
attempt. A receipt must agree with the stored prefix. A recorded start
excludes a no-start return. A late report confers no launch authority.

For owner reads only use the existing RFC-0015 signed control exchange
at `POST /v1/devices/managed` with the usual query nonce, member
credential and pinned controller. Version one names the controller key
and one of `inventory`, `status` or `stop`, with the additional explicit
reads in §7. Status takes one exact job ID and a
zero-based first shard index. Authorize a current owner before counting
or paging. Omit retired bindings from inventory. Return up to 64
consecutive shards with job-wide counts and the latest attempt per
shard. Reject mismatched owner, job, bounds, state, count or time.
No read makes a decision. Never accept a display or execution
key here.

Use one view for the owner's terminal and JSON. Show assignment,
reported start and observation time, pending handback, interrupted
attempt, retry and audit wait separately. A start report is historical
evidence, never proof of present GPU use. At loss of authority clear
the view. Reopening the same job reads a fresh page. Never merge
counts across pages. A deliberate RFC-0012 handoff may export counts
only, with a fresh opaque reference and the existing expiry. Count
work waiting for audit as open. Exclude identities, devices, private
scope, text, costs and outputs. A reader cannot choose targets, start,
approve, interrupt or stop work. All managed intake remains off.

Extend this same read with `stop` and one exact `request_id`. Return
only that request ID, revision and one set of counts under the
same observed time. Apply RFC-0019 §§4.1 and 4.3. Keep intake, pending
interruption, unknown execution, confirmed execution, idle and
confirmed handback separate. Unknown, pending and confirmed partition
the original target count. Confirmed execution requires intake closure.
Idle and returned are disjoint subsets of confirmed execution. Never
combine targets from different requests, generations or reads.

Return intake-only counts for a legacy stop without a snapshot.
Refuse a missing request or invalid evidence. Display the snapshot
only to its owner. A read-only invocation cannot retry a stop request.
A stale or unavailable read cannot advance the displayed counts.
Exclude all device, grant, execution, physical pool and host details
from this reply. Do not change RFC-0015 response shapes.

### 3.5 Local acceptance test with a fixed runner

An explicit, normally skipped test may join the isolated owner queue
to a fixed local MLX runtime. Use an empty private home and ledger,
one owner and one executing device, ephemeral test credentials, synthetic
open inputs and previously installed weights. Never join a live
Guild or enable a service. Never obtain data or driver code from a
participant. No result, fee, peer, publication or trial credit can
cross this boundary. The host reservation and its release in this
test are simulated. This grants no eligibility to share a physical
pool. Keep machine-specific evidence out of the repository.

Follow §3.2 through the same two live checks. Derive the complete
local runner input from the verified job, task and grant. Prepare
inputs outside the controller and reservation transactions. Pin the
prepared input and one new local unit to the exact attempt. Refuse
changes to the owner, lease, shard, runtime, item range, model,
dataset, bounds or quote. For this trial require generation with
no output or score inputs. Hold the final fences only through
synchronous launch and arming the independent local timer. Do not
wait under those locks for model output or remote operations.

Observe a real child before reporting a start. On a veto during
execution require a confirmed reap, discard all partial output,
reconcile the exact interrupted attempt, and retry only in a new
window. On completion require the fixed verifier and the §3.3
handback, signed delivery and original acknowledgement. Leave the
result awaiting independent audit. Reusing this trial outside the
test requires an independently enforced host fence and a separate
operational decision. In particular this does not test sleep,
simultaneous loss of the process and its guard, or external tenants.

For the stop test only, pair one additional idle device which stays
offline throughout the run. Count it in the intake request. Never
invent an acknowledgement or an exit for that device. Compare a
finish within the current permit to loss of the reservation during
the same drain. A veto takes priority. A trial which discards a
completed result after an intake stop must refuse a fresh submission
without the full stop evidence, then surrender that exact grant and
verify the handback. Neither path earns credit. Use the counts in §3.4.

#### 3.5.1 Fixed container rehearsal

The same private trial may instead use the pinned vLLM writer under
RFC-0019 §4.2.1. Require the exact verified generation assignment,
locally cached weights, the selected input range and the same output
verifier. The container sees the fixed model mount only. Match its
memory allowance to the reserved runtime and single-device ceiling.
Preserve the original signed permit across preparation. Never send
input on an unconfirmed attachment. Recheck the signed job and the
bound unit at launch. A start report needs an actual running unit.
An observation of terminal state alone cannot establish delivery.
With confirmed exit but failed attachment, missing output or failed
validation, retain the exit and reconcile as `interrupted` with an
empty result after confirmed physical handback. Never change an
unknown exit to a return.

Keep fault probes separate from accepted output. A test-only phase
probe may observe the fixed driver during loading, generation and
scoring. It must not change a job's runtime definition, supply code
from a participant, submit output or claim a score. Record how each
phase was observed. A working trial does not qualify a shared host
or open a network endpoint.

#### 3.5.2 Paired owner trial

An isolated home may run §3.5 and §3.5.1 on two owner devices in
one four-shard job. Use the per-offer form in §2 if the fixed writers
differ. Authenticate the private test transport. Keep the live local
launch decisions and reservation books on the respective machines.
Require the same enrollment and grant checks as for a single device.
No peer, publication or audit authority is added. Retain each exit
and handback, cancel an attempt on one device and restart the controller
before retrying only the missing work. An unselected third device
polling first must receive no grant. A waiting answer is sufficient.
At each device use only a dedicated test pool or one qualified under
RFC-0019 §1. Keep evidence from simulated hosts or replayed output
separate from actual paired execution.

The paired test runs an isolated controller with a single writer
of its state. Only that controller can change permission. Serialize
each admission and the next decision in that one test. Check the
controller before entering the worker transaction. Never wait for
the other end while holding either transaction. Recheck the signed
attempt, enrollment and local fences. Consume the exact controller
reply once within 250 ms of starting its check, separately for launch
and input. The time bound limits test latency. It cannot protect
against concurrent revocation in a deployed controller. Do not
install this transport or its test credentials.

For the container, wait for the independent timer to confirm an open
input gate with the unit running before reporting a start. A delayed
input approval can still leave a running unit to interrupt and reap.
Even on an unexpected failure, require the confirmed exit, exact
handback and reconciliation before counting a return. Exercise
missing and invalid output separately. Require no delivery or credit
for either. Never claim a handback from loss of the test link.

## 4. Verification boundary

Acceptance is provisional. Retain the manifest and its original signature,
enrollment witnesses, provider order, permits, grant, submitted bytes,
delivery, acceptance and audit decisions. Attribute all attempts, cases
and NCU to the member. A device cannot spend, settle, vote for its
owner or supply a second independent score. Use the original receipt and
score validation rules with a separately verified delegation chain.
Do not insert the execution key into a legacy member signature field.

For the isolated own-machine path, require independent likelihood
checking of every shard. Exclude requester and writer from every score.
Do not apply the legacy trusted local timeout waiver. With too few votes,
show pending until the audit deadline. At timeout or cancellation end
unresolved work as unverified, without writer credit. Preserve accepted
scorers' claims and any prior verdicts. In the isolated trial record
quotes only. Before real posting, reserve generation and required audits
at assignment under the immutable price and policy, then reconcile
each reservation once under its logical slot and verdict. Charge and
credit the same member on a self-write, pay actual eligible scorers,
release unused holds and retain publication escrow under existing rules.
Cancellation cannot certify a result or erase obligations.

Before enabling cross-Guild assignments define and review a compatible
account proof that binds the accepted evidence and audit outcome without
exporting private device identifiers. Until both brokers can verify that
proof, decline such grants, settlements and relays. Keep existing peer
accounts and publication checks unchanged. Do not declare a job verified
for lack of auditors. Preserve the original cancellation, bond, dispute
and publication rules. A lying owner can waste time or submit garbage.
The existing independent audits and penalties must still apply.

### 4.1 No independent score by the deadline

The private writer queue in §3.3 has no voting path. On the first
acceptance, freeze the controller's `audit_window_hours` for that shard.
Add that many whole hours to the signed acceptance time in integer UTC
milliseconds. Reject overflow. A zero window ends immediately. Permit
expiry, an owner order, a stop request and a later policy change cannot
move this deadline. No restart, redelivery or order replacement starts
a second window. A device of the writer cannot fill the vacancy.

Schema 48 keeps the window separately from the original receipt. The
receipt's `audit = 'waiting'` records the initial request for review.
Save the window, slot and acceptance time in the same transaction. For a
pre-48 receipt there was no recorded duration. Give it the original
default of 24 hours from acceptance, never from upgrade. Opening a
database grants no new authority and does not collect any votes.
Stop older writers before upgrading. The upgraded database must also
reject a new receipt without its matching window, including attempts
by an older connection that remained open.

At observation time strictly before the deadline the receipt is pending.
At and after the deadline its result is unverified. Project the state
as of the signed observation, even between housekeeping rounds. A read
cannot write a decision. Before housekeeping a clock correction can
change the projection, never the deadline or any permission. Housekeeping
records the expiry durably with effect from the original deadline. Reject
an observation earlier than a recorded expiry if the clock goes back.
Check every accepted slot in the job for a matching window and receipt
time, even outside the requested page. Refuse the entire observation
on a mismatch, missing window or future acceptance. A replay needs its
original window too. Never reconstruct one after migration. Return the
original receipt on exact replay even after expiry or clock rollback.
Leave the slot accepted.
Do not retry it, award credit, count an audit or make an artifact.
This rule applies only to the queue with no votes. A future scoring
path must preserve earlier votes and verdicts under §4.

In §3.4 use the phase `audit_expired` for such a returned attempt and
include `audit_deadline_ms` on its return only. Require a finished
return with start evidence and an acceptance before permit expiry,
as for a pending audit. The deadline must be a whole unsigned 32-bit
number of hours after acceptance and no later than the observation.
Include `audit_expired` in job totals only when positive. The five
disjoint counts include both pending and expired receipts separately.
Reject pages inconsistent with these counts. Keep the old wire shape
until an expiry. Older strict readers must reject an unsupported page.

### 4.2 Remembering the original audit draw

Two different samples can both fit the same output. On first acceptance
the home controller signs a private record of its actual choice. Use the
signing payload `hearth/managed/audit-draw/v1` with these fields in order:

1. The logical slot ID.
2. The §2 reference of the signed `accepted` body.
3. The frozen audit duration in hours as a big-endian u32.
4. The exact stored draw bytes, a compact JSON array of ascending
   unsigned decimal positions. With at most 128 u32 positions the
   largest encoding occupies 1,409 bytes.

Store only the detached signature with the window. This local proof
has no wire envelope. In the first acceptance transaction read back
the receipt, draw, hours and signature, compare them with the originals
and verify the signature before commit. Roll back the whole acceptance
on a mismatch. Verify the signature again against the pinned home
controller key before returning a recorded receipt on replay,
recovering its start or reporting the job, including accepted slots
outside the requested page. Keep checking that the draw is possible
for the recorded output on replay. On any disagreement fail the read.
Never draw again or sign a replacement during recovery.

Schema 49 preserves the bytes present at upgrade for earlier receipts
as a frozen, unsigned comparison copy. It cannot establish the original
choice before migration. Require a matching copy for these old records
and a signature for every new window. Do not infer legacy status from
an absent signature alone. A missing or oversized draw cannot become a
comparison copy. On every read require the exact compact encoding of
1 through 128 strictly increasing u32 positions, including for a legacy
copy. An invalid historical draw makes its receipt unavailable.
Prevent a stale writer from adding unsigned windows.

Keep this evidence local. The worker still receives the original §2
receipt and an agent sees only the allowed aggregate. This record
detects changes to stored choices under the pinned controller. It
cannot establish fairness of the draw, prove an independent score,
or protect against a controller that deliberately signs a new history.

## 5. Interoperability and rejection cases

Pin signing vectors for each record. Change each field and each link,
sign with the wrong role, and substitute a valid delivery from a different
lease. Include a finish before and after start, a lost successor and
delivery with expired presence but a valid permit. A four-shard
rehearsal uses two authorized machines and a third
earlier but unauthorized poll. Stop one machine during a shard. Lose
the final reply, restart and replay the delivery before and after expiry.
Require four distinct acceptances, no double accounting and no extra
auditors. Include stale execution events, mixed-version peers, a valid
score for the wrong positions and an unauthorized display as negative
controls. Use the same tests with the correct evidence to show progress.

## 6. Admission of a live owner job

This is a proposal. The private queue and the paired trial do not
implement live admission. Keep both capability flags `managed_submission`
and `managed_intake` false until the applicable path has been implemented,
independently reviewed and accepted. Version strings, profile creation,
an unsigned estimate and the ability to inspect a job confer no rights.

### Negotiation and approvals

Require an exact, mutually supported admission version on the authenticated
home controller, owner console and each selected execution worker. Bind the
version, home, member, configuration generation, expiry and a fresh request
reference to the authenticated decision. Reject absent capabilities, an
unknown version or an incompatible schema before reserving anything. Treat
a failed exchange as unavailable. Keep the old submit, worker, listings
and device-control paths independent.

The console verifies the pinned account and original manifest bytes.
The requester signs the manifest under §1. The provider, even when the
same person, issues a separate order for the exact current offers. The
controller rechecks both against its durable registry. The visible set
of devices can be wider than the selected set. Selection must never widen
after signing. A different device set, device generation, manifest or
controller requires a new review. A new order for the same job must obey
the replacement rules in §1. A review reference cannot sign either record.

### Durable decisions

Apply the request and reply authentication in §3 to admission and
admission lookup, including refusals and absent records. The requester
signs the exact admission body, binding the request reference, version,
home and controller key, account, route, job ID, signed manifest digest,
signed provider order reference, spending limits, publication terms and
expiry. Keep these distinct from the manifest and provider signatures.
Only the original authenticated owner can look up the decision. Require
the pinned reply to bind the lookup challenge and original request digest.
Durably record the exact body, account, request reference and job ID on
the owner console before the first send. Serialize disposition by account
and reference, enforcing job uniqueness in the same transaction.

```text
draft -> owner review -> rejected / expired
                      -> signed intent persisted -> send once
                             -> receipt -> admitted / refused
                             -> no receipt -> lookup only
                                    -> matching decision -> admitted / refused
                                    -> unknown -> hold for reconciliation
```

| Event | Required behavior |
| --- | --- |
| First authenticated request | Atomically persist the request reference, account, version, exact signed bytes, job ID and first disposition, including a refusal, before returning a receipt. |
| Same reference and exact request | Return the original decision to the authenticated owner. No second job, charge or delivery. |
| Reused reference with different content | Refuse. A distinct reference for the same job cannot create a second job. |
| Silence or lost reply | Look up the original decision by account and reference. No resubmission, replacement or reuse of the approval while unresolved. |
| Expired or revoked authority | Reject new work. A previously committed receipt remains readable by its authorized owner. |
| Stop during dispatch | Serialize issuance against the durable stop records. Reconcile remote and local decisions as in RFC-0019 §6. |
| Restart | Recover leases, delivery decisions and unanswered handbacks before new grants. Hold uncertain attempts and charge each logical slot at most once. |

Store a durable reservation intent before requesting a physical slot.
Correlate the external grant with that intent and fence its epoch.
Recover an unanswered request by observing the exact intent at the
arbiter. No process may start during reconciliation. Release a confirmed
unused reservation through its own authority. Keep unknown ownership
quarantined. A timeout alone never proves return. Run the failure cases
before and after each durable transition, including a second simultaneous
request and an unselected device polling first.

Apply §4 independently of delivery. No operator may promote a test receipt
into a verified result, authorize publication or post NCU on that basis.
A private trial cannot introduce a different writer or Guild.
Independent home scorers remain subject to §4.

## 7. Preflight for an owner selection

Use a distinct `capacity` query under the existing authenticated private
inspection protocol. First use a signed `capabilities` inspection. Require
capacity version one and explicit values for managed submission and
intake. This version requires both to remain off. Apply the 45-second
time bound to both responses. A compatible controller advertises support
separately from submission. Bind the sorted explicit list of at most 32 device IDs
and generations, the declared primitive, model commitment, ordered pinned
runtimes and positive memory requirement to the request. A valid empty
selection permits a zero-count report. Reject duplicate, unknown, revoked
or substituted targets and a mismatched home. An old controller may refuse.
No automatic fallback to broader listings is permitted.

Check the selected bindings and latest applicable permissions in one
controller snapshot. Classify stale presence, missing, withdrawn or
expired consent, incompatible work or model, insufficient memory,
occupied logical or physical capacity and missing reservation evidence
separately. Recheck the current stop revision, accepted runtime and
signed offer. Include competing private and scoped reservations. A
locally open slot with no enforceable external evidence is unconfirmed.
A broker cannot grant itself physical authority by returning a count.

Bind the answer to the query. Require exactly one classification per
selected target and check the observation time. A failed authenticated
read yields no usable observation. The owner's detached projection
contains only counts. It reports zero confirmed free slots while host
enforcement is unavailable. Every observation is historical. Discard it
after at most 45 seconds and never use it in place of the live poll,
reservation, consent, stop, launch or input checks.

## 8. Provisioning an execution binding

### Three local decisions

Keep RFC-0015 enrollment independent. Grant neither execution nor
permission to share by installing a public binding. Use the following
file exchange even when the three roles share one machine. Each role
requires a trusted, independently obtained `Host` pin as defined in
§1.1. Treat a pin as sensitive even though it contains no secret key.
An offer, a status report or a binding cannot supply its own pin.

1. On the worker, require its current confirmed control pairing and
   generation, unchanged worker configuration, a recent authenticated
   reply and no unacknowledged stop. Verify the pairing against the
   independently provisioned host. Prove possession of its separately
   provisioned execution key by signing a fresh §1.1 binding valid for
   at most 15 minutes. Read the key only from a private source. Never
   put secret bytes in arguments, output, exported state or a log.
2. On the owner console, read the original pairing and signed binding.
   Require the pinned owner and home, local pin and challenge lifetime.
   Use the signed RFC-0015 owner list of control pairings. Check the
   same target, generation and pairing digest, no revocation or pending
   stop, and a report less than 45 seconds old. Check the pairing's
   original lifetime at control registration as in §1.1. The managed
   inventory cannot supply this initial evidence.
   Review the binding reference and public fields. Only a
   deliberate confirmation of that exact reference may sign an
   enrollment. Repeat the checks on confirmation. An agent snapshot
   or display credential can perform neither operation.
3. At the controller, the operator supplies the independent pin and
   completed registration locally. Require the existing home key,
   domain, database and exact binding reference. Use the transaction
   in §1.1 for first registration and for resolving a missing response.
   Check that the first registration still has a fresh control report
   with no unacknowledged stop under that transaction. A committed
   decision can be recovered without a fresh heartbeat. A byte-equivalent
   replay of the same registration must not advance any clock, open
   intake, register a different worker, or reset stops.
   Registration survives a controller restart. A revoked or replaced
   device must not appear in the active inventory.

Exchange only strict, bounded JSON documents. The worker exports the
original `pairing` and `binding`. The owner's registration adds the
`approval`. Preserve the existing record encodings. Each new review
or registration checks the current account and retained keys. Keep
these files separate from agent exports. No new network write route
is needed for provisioning. Registration binds identities only. Require
the exact current profile and consent revisions and both current stop
barriers independently before issuing or renewing a local permission.

### Worker conditions

Evaluate the worker's own reviewed profile separately from the
controller. Default to no permission. Require an exact allowed
recipient, member key, home, device generation, execution identity,
physical pool, runtime and workload under §1.1. Accept only a
one-slot policy, an allowed reservation mode and amounts that fit
both the local admission budget and the current available memory.
A configured memory estimate is not a hardware cap.

At selection, launch and input, sample local conditions anew. Use
the configured Monday-based weekdays and fixed UTC offsets. A window
includes its start and excludes its end. Overnight windows belong
to their starting day. Use a single offset for daily accounting,
refusing ambiguous offsets or missing usage. Count held time against
the daily allowance. Never reset on a restart or a clock rollback.
Limit the next permission to the earliest window end, daily limit,
date boundary and other deadlines. A refresh requires fresh evidence.

Use the one physical pool ledger across profiles, including any
controller-managed bookings. Conservatively count the full authorized
interval, including an early return. Count each ticket only once.
Require complete history, a durable nondecreasing time of observation
and one fixed accounting offset. Reject a new offset when it could
discard a charge. A free slot, a current booking and a held ticket
are different observations. Serialize reservation intent and acquisition
on the shared ledger. Account for the full interval exactly once on
recheck, even when a booking becomes a hold. Apply the lowest approved
daily limit for this pool and day across profiles. A new profile or
higher setting cannot lift that limit before the next day.
Check the exact reservation again after acquisition. Refuse a
reservation that outlives a limit.

The host authority installs the complete approved set of worker
profiles for the physical pool. This is a separate local decision
from pairing or changing a profile. Bind the full reviewed settings
of each profile, the fixed accounting offset and an increasing
revision checked against its predecessor. The first version requires
a single fixed accounting offset for the lifetime of that book.
Record the minimum daily limit in the same transaction as the
approval. A worker cannot learn the approved set from a successful
scheduling check. Missing records, an empty set or a profile outside
the set prohibit use.

Apply reductions even while another profile holds the slot and even
when the stricter profile is outside its own window. Zero prevents
use. A profile's hours still apply separately to its own work. Track
the current minimum separately from today's lowest approved limit.
At local midnight carry the then-current set forward. If the first
change on a new day raises the limit, count the previous set in that
day's floor too. Never use an offset switch, a stale revision or a
clock interval spanning two dates to move the floor. A new approval
cannot authorize or extend an existing grant.

For a scheduled claim, recheck the original booking clock and
shutdown margin under the same transaction as the usage and target
lookup. Fresh samples after a wake cannot make an old booking current.

Require positive evidence of external power or idleness when required.
Stop at the configured thermal or load threshold. Reject stale,
missing or inconsistent required observations, another occupied slot,
changed settings, unconfirmed ownership and pending stops. Only the
same pool, epoch, ticket, holder and bound attempt may recheck its own
slot. Distinguish a settings check, a local permission and independent
proof of physical authority. For a fixed-runner preflight accept a
local sample for at most one second from the earliest possible
observation, on the same wake generation. A shorter local expiration
takes precedence. This screening interval gives no guarantee of the
time to physical exit.

During execution, independently monitor the applicable limits. Block
renewal, interrupt and reconcile return on a lost local condition,
a missing required sample, revoked consent or an emergency. Restoring a
setting cannot resume work. Preserve the frozen-window exception for
ordinary intake closure, finish requests and a controller disconnect
under RFC-0019 §3. None can extend authority.

A user-supplied sample, CLI report or an otherwise eligible profile
cannot establish physical authority or start work. The ordinary intake
switch stays off pending §6 and RFC-0019 acceptance.

## 9. Isolated admission rehearsal

Exercise §6 against the private queue of §3.1. This is a library
interface in an isolated controller. It has no network endpoint or
live CLI switch. Never negotiate this version as live submission or
intake. Do not start a service, reserve a GPU, publish an artifact or
modify an account balance. The controller and all devices must opt in
to the rehearsal independently. The initial route admits only an
owner generation order at generation one.

### Authenticated input

Use the §2 signing rules, a separate domain for each statement and
strict records. For this version the plan and complete request have
a canonical representation. Use compact UTF-8 JSON in declared field
order, without extra whitespace, duplicate fields, alternate escaping
or a trailing newline. Preserve the manifest string byte for byte.
Limit the complete file to 512 KiB. Sign small digests with the
existing bounded record format. Require an exact round trip when
reading the file. All digests use SHA-256.

1. Construct an intent for route `isolated-owner`, version 1. Bind the
   full owner account, fresh request ID, owner draft ID, reviewed
   profile revision, job ID, manifest digest, signed order reference
   and digest of the complete owner plan. The plan includes the original
   manifest, signature, salt, signed order and ordered signed offers.
   Bind the debit limit of zero NCU and the absence of publication
   authorization. Preserve the publication and pricing terms in the
   manifest. The intent interval must fit within the order and the
   original draft lifetime.
2. Require a distinct signed statement of support over this intent's
   reference from the home key, followed in offer order by one from
   each execution key over the same reference and its exact offer
   reference. No control key can supply this evidence. A participant
   with no compatible statement cannot enter the rehearsal. These
   records attest protocol support only. They confer no execution
   authority.
3. The owner must bind the exact reviewed intent to its own approval
   after checking support. Include the digest of the ordered signed
   support array in this approval. A draft, reader reference or support
   statement cannot replace that signature. The local owner record
   must match the draft, profile revision, route, pinned keys, job,
   manifest, device selection and expiry. Never derive a signature
   from a review token. Do not expose any signing or admission path
   to a summary or MCP reader.

### Signed purpose and timing

Use the domain `hearth/trial/TYPE/v1` for all the records below,
including the order. Keep §2 field encodings. An account is the Guild
domain, Guild key, member ID and member key. Encode each flag as a
single byte, 0 or 1. The intent is referenced by other signed records.
It is not independently signed. The following fields are in order.

| TYPE | Fields |
| --- | --- |
| `order` | Same fields as a §2 per-offer order, always including a count and one runtime per offer |
| `intent` | Owner account, version, route, request ID, draft ID, profile revision, draft creation, draft deadline, job ID, manifest digest, order reference, plan digest, debit limit (unsigned big-endian 64-bit), publication flag, issued, expires |
| `support` | Intent reference, literal `home` or offer reference, signed time |
| `approval` | Intent reference, support array digest, owner signature time |
| `receipt` | Request ID, complete admission digest, job ID, admission flag, recorded time |
| `lookup` | Owner account, route, request ID, admission digest, challenge ID, issued |
| `answer` | Lookup reference, issued, then either `absent` or `decision` followed by receipt envelope version, receipt reference and signature |

In the order JSON use `{"isolated":["RUNTIME", ...]}` as the value of
`runtime`. Even a single offer and a homogeneous set use this object.
Older readers cannot parse this form. Current controllers must reject
it at ordinary insertion, including before receiving an admission.
An ordinary order is never valid in this route. Do not construct a
signed ordinary order as an intermediate step. Removing the route
marker changes the signing payload. The only supported route for
admission and lookup is `isolated-owner`.

The intent begins no earlier than the draft and order. Each support
statement is signed during the intent interval. Require an owner
signature time at or after each support time and before expiry.
A new submission arriving before its owner signature time receives
no decision. A positive receipt must be recorded within the interval
and no earlier than that signature.

### Atomic admission and recovery

At the home, authenticate the exact input, account, key and home
before consulting any decision. Key the decision by member, member
key and request ID. Store the complete canonical request and signed
receipt in schema 45. An upgrade creates an empty decision table.
Do not infer signed decisions from existing private jobs. Test with
a disposable database. An older build must use its pre-upgrade
backup when returning to an older schema.

An identical request returns the same receipt even after
its validity window. Reject conflicting content without disclosing
any receipt. Bind a receipt to the digest of the complete canonical
request, the disposition and time. Keep the request, signed receipt
and successful queue insertion in one transaction. The rehearsal
charges zero NCU, even after replay.

Dedicate each approved execution offer to a single isolated admission.
Reject an offer already listed for an earlier job. Block a later ordinary
order using any of these same offers. Recover completed earlier poll
answers, but refuse a new legacy poll for a dedicated offer before it can
advance a physical epoch. Exclude admitted jobs from all earlier poll formats, including a
valid request signed by the same execution key. A poll must bind the
exact admission, order and reservation under a separately supported
dispatch protocol. Until that exists, the job stays queued. Do not
allow the earlier private insertion path to replace an admitted job
or reopen a refused proposal. A refused admission targeting an existing
ordinary private job cannot change that job's previous permissions.

Use a savepoint for a new queue insertion. Check current controller
configuration, enrollment, fresh contact, consent, both stop barriers,
order lifetime and exact candidate set. Refuse replacements through
this route. A second reference cannot install the same job or
reuse the member's order ID, even after a recorded refusal. Track
that ID independently of the job and draft. A policy refusal, including expiry, records a
negative receipt and leaves no new job or slot. Storage errors and
uncertain outcomes must never become policy refusals. Roll back all
changes and require reconciliation if a receipt cannot be committed.

Distinguish a conflicting replay from a new request. Return no
receipt for different bytes under a spent request ID. For a new
validly authenticated request that reuses a draft, job or member
order ID, store its own negative receipt without changing the earlier
decision. A refused attempt cannot revoke an existing ordinary order.

At the owner, serialize confirmation with decline, expiration and
profile edits. In one immediate transaction check the explicit intent
reference, the original pending draft, the current profile, support
and time, then sign and persist the attempted send. Enforce draft and
job uniqueness separately. If the check fails, expose nothing to a
sender. If time becomes uncertain after commit, permit lookup only.

Before first dispatch, persist the canonical request under a unique
owner, proposal and job, marking the send as attempted in the same
transaction. A crash before sending may leave an unresolved intent.
Never issue it again. Accept only a receipt that verifies against
the saved bytes and pinned home. Keep unresolved intents across
restart. To look up a decision, sign the account, original request
ID and digest, a fresh challenge and issue time. Require a current
authenticated owner and a clock difference of at most ten seconds.
The home signs the exact lookup reference, receipt reference or
explicit absence, and time. Verify that reply against the original
lookup, clock and pin. Absence and silence leave the intent unresolved.
A new send requires a distinct draft, independent review and new job.
Persist the verified receipt as the owner's terminal disposition in
one transaction. Never overwrite a decision or turn it into an
unresolved attempt after a delayed negative lookup or missing reply.

For §6 receipt recovery, the authenticated owner must still match
the registered member ID and public key, the pinned home and the
role checks. A suspension or stopped standing blocks new admissions.
It cannot hide an already committed positive or negative receipt from
that same owner. Return only the original decision on an exact replay.
For an inquiry with no such receipt, keep the active-member check.
Refuse an unknown member, a changed key or a different home even for
a previously recorded job. Never reactivate work by reading a receipt.

## 10. Dispatch for an isolated admission

Use RFC-0019 §7 in the §9 rehearsal. Only a controller holding the
exact positive receipt and original plan may consider a reservation.
Never promote the old poll format, choose a different job or expand
a device set in response to a full queue.

### One request

Keep the §3.1 signed hold and poll intact. Add an execution signature
under `hearth/trial/dispatch/v1` over the admission digest, order
reference, job ID, random host intent ID, original poll reference and
the required remaining time in milliseconds (positive, big-endian
unsigned 64-bit, including execution and shutdown). Require the exact
selected offer and host at the original generation, the same policy,
the same reserved pool and fencing epoch. An unselected device cannot
obtain an assignment by arriving early. Require positive capacity and
enough remaining time at the worker and controller. The time estimate
cannot extend a lease.

In addition to the signed hold, require the registered enforcer of
that pool to sign the dispatch reference under
`hearth/trial/reservation/v1`. The reference commits to the admission,
order, job, intent, poll and minimum time. The poll binds the signed
hold, including the exact reservation commitment and epoch. Require
both the worker and the enforcer signatures. Recheck the saved
reservation and dispatch terms at the enforcer before endorsing.
Persist both proofs with the original request for replay.

Before the first send, store the original authenticated request under
the corresponding physical intent. Do not send a fresh request on
timeout. Resolve the original dispatch at the same controller. Retain
silence and absence as unresolved. Do not grant a new attempt on a
lookup or start an attempt recovered during reconciliation.

The controller exposes two separate local library operations. Only
`dispatch_trial` may decide an unseen request. `lookup_dispatch`
authenticates the same original poll and reads only a matching saved
decision. No decision means absence, even for a current poll. Do not
change an epoch, claim a slot or issue a refusal during lookup.

Authenticate each lookup separately. The worker signs under
`hearth/trial/dispatch-lookup/v1`, in order, the dispatch reference,
SHA-256 in lowercase hex of the compact JSON of the whole original
trial poll (including all signatures, in declaration order), a fresh
32-character lowercase hex challenge distinct from the poll and intent
IDs, and the UTC time in milliseconds as a big-endian signed 64-bit
integer. Require the same execution key, controller and authenticated
original poll. Permit lookup after lease expiry. Require positive times,
a query no earlier than the poll and at most ten seconds of clock skew
between the query, response and verification.

The pinned controller signs under `hearth/trial/dispatch-status/v1`
the lookup reference, dispatch reference, UTC response time encoded
as above and either `absent` or `decision` followed by the original
dispatch acknowledgment's big-endian version, body reference and
signature. Verify the nested decision against the original poll and
admission before storing it. Its decision time cannot be later than
the response time. Discard mismatched, unsigned or stale answers.
A signed absence grants no permission to send again or release a hold.

Keep this recovery route available to the same registered execution
key after a stop or suspension, including a signed absence. It gives
no authority to create or replay work at a stopped account. Check
the registered account, home, role separation and host even for a
read. Deny the owner's ordinary attempt reader access to trial polls
and decisions, including after surrender.

### One durable decision

Use schema 46 to associate each new trial poll with its exact admission,
intent and signed dispatch. Keep this association in the same immediate
transaction as epoch fencing, slot assignment and the original signed
poll answer. Grant at most one open shard per physical reservation,
taking the lowest eligible index. Check current settings, enrollment,
consent, both barriers, lease, freshness, memory, available time, owner
concurrency and physical pool occupancy before committing. Preserve the
same checks as §3.1. Recheck effective deadlines before returning the
grant. Serialize the decision with controller stops and withdrawals
in the same transaction. After a local cancellation that lost to a
recorded poll, reconcile by lookup and never-started return only.
The grant can confer no right to start. On a late decision preserve
the consumed physical epoch and roll back only the tentative allocation.
Save a signed refusal for that poll instead. Roll back the entire
transaction if a decision cannot be stored reliably.

Bind a signed controller acknowledgment under
`hearth/trial/dispatch-answer/v1` to the dispatch reference and
the original allocation reference. Persist it for immutable recovery.
The exact request, authentication, references, grant, offer, order and
reservation must match. Exclude trial decisions from old poll replies
and old decisions from trial replies. Do not synthesize decisions for
earlier polls. Only the original route and exact request can obtain
the same result, including waiting or refusal. Reject conflicting reuse
of a poll or intent. The owner and agent read models never expose
reservation authority.

### Assignment and return

The dispatch version in this section permits allocation only. Under
the persisted order, deny all earlier launch and input paths, start
reports, and first result acceptance. Never authorize an ordinary run
by extracting the signed allocation from its trial envelope. Allow
only a matching never-started handback with its signed surrender.
Expiration alone cannot close an isolated attempt.

The worker records the exact controller reply before deciding on a
launch. Only a valid grant can bind a logical attempt to this hold.
Keep the physical and logical records through refusal, expiry,
interruption and restart. Before recording the exit, first save the
signed decision and, on a grant, the matching attempt as in RFC-0019 §7.
If there is no grant, prove the unused
reservation was returned before another poll. For a grant that could
not start, pair the verified never-started handback with the exact
surrender. Charge neither a result nor NCU. Keep both decisions through
a lost response. Verify handbacks and resolve the prior attempt at the
controller before closing the intent. An unknown outcome always blocks
reuse. A recovered grant authorizes no automatic launch.

The experiment path remains a private, isolated rehearsal. No HTTP
intake, ongoing service, arbitrary command or public upload is part
of this protocol.

## 11. Filling a private selection

In the §10 rehearsal the workers pull work. An open slot is one
logical shard. Each eligible request claims the lowest open index,
up to one outstanding grant per physical pool. Serialize this choice
with the order's concurrency limit, the owner limit, the occupancy
of each pool and the fencing epoch. Count the owner's ordinary and
borrowed leases, unreturned managed attempts and unreturned scoped
bids together, as for allocation. Devices can arrive in any order.
There is no fallback to a machine outside the signed selection.

Keep a read-only, local controller explanation for operators. Require
a verified admission and the matching positive receipt, an active
owner and the same persisted order. Read the queue and every approved
offer in one transaction. Use the order's own device sequence. Include
the observation time, number of open shards and number of unreturned
attempts. An unreturned attempt continues to occupy its pool even if
a permit expired. Reject a closed, retired or inconsistent order.
Do not substitute the latest permission for a different signed offer.
Report occupancy independently of the reason for waiting. In particular,
a requested stop, confirmed closure, expired permission or stale contact
does not free a pool. Show these conditions even for an occupied pool.

For each device distinguish an occupied pool, unavailable permission
or contact, no open shard, the order and owner limits, and insufficient
remaining time. Accept only a positive duration estimate for each
offer in the exact signed order. Include the shutdown allowance. Use
the strict end of the shortest applicable offer, order, controller
lease and initial permit. This estimate is advisory. A candidate awaiting
a reservation has no grant and no verified host capacity. Only a §10
decision with a current host intent, actual reservation and signed
duration can assign a shard. The explanation cannot open an intake,
reserve a slot, change a fencing epoch, authorize a launch or generate
a substitute poll. Do not expose physical identifiers or signing
capabilities in an agent summary.

With four open shards and two approved devices, initially allocate
at most two, one per device. A third device polling first cannot take
one. When both pools are occupied, keep the remaining shards open and
report the two busy pools until a verified return. A restart, repeated
observation or duplicate poll does not create another attempt.

For a failed launch, exercise §3.3 with the stricter §10 surrender
rule. Recovery cannot turn a recorded poll into a second attempt.
On a new reservation with another approved machine the controller
may allocate an open shard only after the previous attempt for that
shard has a verified handback and surrender. Charge the same owner
failure limit on that shard across all of the owner's devices. Leave
an exhausted shard closed even when another device is free. Never
advance the attempt on an unrelated held shard. This version cannot
exercise a completed GPU result or reuse a running attempt.

### Changes between attempts

Apply the current owner and total failure ceilings to each shard.
When activating a controller with device control, retire any open
shard that already reached either ceiling. A later increase cannot
reopen a closed shard. Never close a held shard, synthesize a return
or discard an accepted result during this check. Recheck the limits
when selecting a candidate and a shard, including after a restart.
A job with only exhausted shards must not block another eligible job.
Do not count an exhausted shard as open in a distribution or owner
observation. Keep observations read-only.

A stored open state alone cannot prove that an isolated shard may be
retried. Before a new grant, check that the selected slot and attempt
number agree with its history. A first attempt must have no predecessor.
For a retry require the last recorded assignment, signed never-started
handback and signed surrender for that same slot, attempt and order,
verified against the saved decision and return time. A new decision
cannot precede the return. Reject inconsistent history without making
a new assignment. Preserve the previous decision and hold on uncertainty.
The distribution explanation checks these same prerequisites for
open shards. An owner reading a returned trial attempt may see a retry
or an exhausted shard only with the corresponding evidence. These
checks do not grant authority to start.

### A single active ceiling

Use schema 47 to store the active ceiling alongside the controller
audience. Upgrades begin without an active value. Serving with device
control activates the policy and retires exhausted open shards in
the same transaction. Opening a database, registering a device or
reading an observation cannot activate a policy. Starting without
device control cannot loosen one. A controller with no active limit
cannot grant a managed owner shard or declare a retry available.

Use the smaller of the active ceiling and the connection's own ceiling
for selection, issue, return, distribution and owner status in each
transaction. This applies even when a different connection received
the original poll or holds the only copy of a return. A stricter
reader can withhold work. A stale, more permissive connection cannot
reopen or grant a shard in excess of the active ceiling. Preserve
replay of the exact signed decision. Earlier binaries require their
pre-upgrade backups.

Treat an inconsistent stored return as a storage failure. Roll back
the new poll, including the tentative epoch, instead of issuing a
signed refusal. After repair only a request known never to have
committed may compete under the same constraints. A worker that
lost a reply must use §10 lookup. Silence or a signed absence
cannot authorize another dispatch.
