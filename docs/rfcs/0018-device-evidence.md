# RFC-0018 — Evidence for one owner's devices

**Draft · isolated conformance exercise only · extends
[RFC-0013 §3](0013-multi-machine-control.md#3-grants-and-evidence)**

## 1. Separate the decision from the work

A member can rehearse four small tasks with one or two of their own
machines. The member chooses the exact installations. Only the chosen
worker, using a separate execution key, can return a result. A member
with two machines still counts as one person. Losing a worker does not
create a new voter, reset a limit or move the work to a new audience.

The first implementation is an isolated, deterministic test Guild.
Exercise the protocol outside the production job and account paths, with
disposable keys, a fixed CPU task and no GPU or external data. It may
use a test controller, worker and console in distinct processes. No
installed service accepts these messages. Do not put an exercise grant
in a workload manifest, a legacy queue, an HTTP lease or a peer message.
Registration under [RFC-0015](0015-private-devices.md) remains control-only.

Support exactly `owner-trial/1` at all participants. Reject any other
version before changing state. This is a different protocol from a
member choosing another person in [RFC-0011](0011-scoped-assignments.md).
It adds no meaning to `scheduling.peers` and no fallback to the member
key. Never relay, pay, settle, score, publish or mark a result audited.
Report results as provisional with independent review still outstanding.

## 2. Who must agree

The console holds the member key. Authenticate that member against
the home Guild. Pin the controller key and the home domain at each
worker. Check current membership and suspension at issuance and receipt.
Use the real member identity for account and concurrency checks.

At enrollment retain the signed control pairing, the member's approval,
the original member key and a registration record. Verify authenticity
and validity at registration time. An unregistered, expired-at-registration
or self-asserted pairing does not suffice. Compare the exact admitted
identity and key at each decision. Reject alias collisions, suspension
and a stopped standing separately. Lifting a suspension never revalidates
an earlier order.

Each worker generates an execution key independent of its registration
key. The owner checks the execution key fingerprint, enrollment fingerprint
and generation together on the intended worker via an independent trusted
channel. The separate key signs a short-lived offer as proof of possession.
A pairing proof alone conveys no authority to run. Never sign a result
with the control key. Refuse any reused member, controller, peer, viewer
or enrollment key, even if retired, and an execution key previously bound
to a different installation. Retain associations until the isolated
Guild is discarded. Never add a test key to a live Guild.

The owner approves one job, one home controller and one explicit
set of one or two offers. Each must belong to a different current device
of that same member. Require the exact enrolled ID, generation, pairing
fingerprint, execution key and stop revision. Missing or stale devices
wait or refuse. Sorting gives the set a single representation and conveys no priority.
A replacement or an expanded audience requires a new
authorization and job identifier. No wildcard, automatic discovery,
alias, selection by order of arrival or selection by IP address.

## 3. Signed transcript

Use strict JSON records with required fields, no duplicate or unknown
members and an overall size limit of 16 KiB per request. Never interpret
a JSON serialization as the signing bytes. Sign with Hearth's existing
`SecretKey`, verify with `verify_signature`. Use `SigningPayload` with
the domain string as its first field. Each value below is one field.
Use UTF-8 for text, big-endian four-byte unsigned integers for counts,
indexes, generations, revisions, fences and attempt numbers, and
big-endian signed eight-byte Unix seconds for timestamps. A record
reference is the lowercase SHA-256 hex of its signing bytes. Verify the
original signature at each link. Signatures are excluded from their
own payload and never stand in for an authorization record.

Each record carries unsigned integer `version = 1` checked before use.
Its fixed domain is `hearth/owner-trial/TYPE/v1`, with TYPE below.
A target expands in place to device ID, generation. Job, device, instance, reservation, lease and offer IDs are 32
lowercase hex characters. Hashes and fingerprints are 64 lowercase hex
characters. Validate every public key, Guild domain and member handle
with the same rules as the existing protocol. The owner is the full
canonical member ID including the home domain.

| TYPE | Signer | Ordered fields |
| --- | --- | --- |
| `offer` | Execution key | Guild, controller key, owner, member key, target, pairing fingerprint, execution key, instance ID, stop revision, local barrier, consent revision, offer ID, issued, expires. |
| `order` | Member | Guild, controller key, owner, member key, job ID, runtime, task count, concurrent limit, issued, expires, offer count, then one offer reference per target sorted by device ID. |
| `grant` | Controller | Order reference, offer reference, lease ID, shard index, attempt, reservation ID, issued, expires. |
| `result` | Execution key | Grant reference, output digest. |
| `accepted` | Controller | Grant reference, result reference, accepted time. |

Use `owner-trial-fixed/v1` for the one runtime. Its only task is to
return the SHA-256 hex digest of a `SigningPayload` in the domain
`hearth/owner-trial/output/v1` with job ID and shard index as fields.
Recompute the digest independently on arrival. The input range is
exactly four indexes, 0 through 3. No paths, scripts, network reads,
metrics, scores, model parameters or user-controlled programs.
The controller can issue at most one active grant per slot and shard.
The signed concurrent limit is either 1 or 2, bounded by the offer count.
A stricter member limit still applies across jobs and devices.

## 4. Authorization and deadlines

Use half-open intervals. Positive issue times cannot be in the future.
An offer lasts at most 900 seconds. The order must fit inside all
included offers and last at most 900 seconds. A grant starts within
the order and expires no later than 60 seconds after issue, the order
deadline, or the end of the local reservation, whichever is earliest.
Use checked arithmetic. During this exercise a grant cannot be renewed.
Never restart a timer on receipt or extend a lease across disconnection.

At assignment the controller atomically checks the order, current member
and device, execution instance, local barrier and one local consent
revision. Require the selected offer reference to occur in the signed
order. Require equality between the required stop revision, the device's
persisted acknowledgement and the offered stop revision for that exact
generation. Require fresh local consent after any stop. Also require
an authenticated report less than 45 seconds old, permitted runtime,
a free slot, a valid exclusive reservation and remaining member capacity.
Refuse a future observation. Use monotonically increasing attempt numbers
per job and shard. A new lease ID must never identify an old grant.
Bind a reservation to one physical pool and slot, target generation,
execution instance, lease and deadline. Different reservation IDs cannot
lock the same slot twice. Reject unknown,
expired, lost, conflicting or inadequate reservations. For this CPU-only
exercise use an injected reservation service with exclusive token IDs
and a controllable clock. It cannot establish real GPU ownership.

One trusted writer serializes the controller, local policy and reservation
facts in this exercise. Check with it online immediately before launch.
A signed snapshot alone is insufficient. A partition, restart, wake from
sleep or uncertain time blocks new launches until reconciliation and
fresh authorization. Reject time regression. In a live rehearsal use a
monotonic deadline derived before the request and the earlier absolute
expiry. In the fixture advance both clocks explicitly. A stop, instance
change, lost reservation, revocation or suspension irreversibly invalidates
that authority, even if the original conditions return in the same second.
Use a durable sequence of decisions, including policy and registration
changes, to order simultaneous events.

Before computing the worker verifies the exact order, offer and grant,
including all signatures, against independently pinned identities and
its own local policy, enrollment, reservation, stop acknowledgements,
instance and barrier. Do not trust the broker to do these checks. A
single durable slot claim serializes work with local stops. The worker
can refuse a fresh grant and may never spend on behalf of the owner.
Serialize the online check and the durable claim as one conditional
decision. If stop wins there is no launch. If claim wins, stop still
blocks any first acceptance. A restart abandons unstarted authority
and requires new local consent. Invalidate all registered offers and
consent revisions covered by a stop, suspension or revocation, including
those in signed orders that have yet to arrive. Recovery requires a
fresh offer registered after the invalidation.
A job/lease replay cannot relaunch an already claimed task.

A controller stop closes new assignments immediately. Worker observation
advances the local barrier before acknowledging the stop. No stale start
can undo a local emergency. For the exercise, an intervening stop,
suspension, revocation, reservation loss or expiry blocks a new result.
Accepting a shard closes it permanently. Reassignment requires an
unaccepted shard and expiry of its last grant. Only acceptance or
expiry releases the member, device and pool capacity. No early release
or refusal can free a slot, even after an invalidation. Expiry permits
the controller to reclaim capacity. It does not prove process exit
or resolve a worker's unconfirmed send.

## 5. Evidence and replay

Bind an offer ID to one proof and a job ID to one immutable order. A
duplicate order only reads existing state. Use the fresh lease ID also
as the allocation operation ID. An authenticated internal operation
identifies the order reference, selected offer, shard and reservation.
Store the first decision including a refusal or unavailable slot. A retry
with the same ID and arguments can only recover that decision. A changed
argument is a conflict. A saved grant is insufficient for a new launch.

The worker persists the signed result before its first send. After an
interruption, resend that same proof. An unconfirmed send
is never payment or a reason to recompute automatically. Atomically
bind the first accepted proof to the grant, attempt, job and shard.
Check the active grant, enrolled owner, validity interval and current
permissions again inside that decision. Require the durable launch claim
for the same grant, instance and reservation, even for a correct signed
output. Reject a different result, a
late first delivery, a second accepted attempt or an unauthorized caller.
A retry of the exact previously committed proof can recover only its
original acknowledgement, even after expiry, revocation or a later stop.
Authenticate retries against the original execution key and verify
the exact grant, result and signed acceptance in the response. A missing
reply, a refusal or an expired deadline alone cannot confirm the outcome.
Replaying a grant or acknowledgement never extends a lease or a consent.

Preserve the signed order, complete selected offers, registration witnesses,
grant, result and acceptance, including the original keys, for inspection.
Verify the chain at its recorded times without treating an old key as
currently authorized. Keep one acceptance per job and shard. Retain
unsuccessful attempts and their original owner. A controller restart
recovers open leases, stop fences and decisions before considering work.
An old console sees the same job and attempts after reconnecting.
These records cannot enter the live receipt, audit or ledger tables.

## 6. Compatibility boundary

A legacy `ShardReceipt` commits to the member identity in
`hearth/receipt/v3`. Never substitute a device key there or remove the
worker signature check. Keep old grants, scoring receipts, workload
signatures, escrow, accounting proofs, offer history and verification
unchanged. A trial proof is invalid on every legacy path. A legacy
receipt cannot fill any link of the trial transcript. A viewer,
pairing key, settings helper or peer cannot authorize a trial.

Real managed execution requires a different, independently reviewed
protocol. It must bind the entire signed manifest, role, runtime digest,
output size and item bounds, score positions, exact score and metric
bits, verification method, renewals and the account evidence for each
broker. Require explicit support at every verifier. Preserve member
history, credit, holds, audit exclusions, three eligible independent
members for external generation and publication under an open license.
Reject mixed versions. No real job may be inferred from a trial.

## 7. Adversarial acceptance

A silent worker can waste one interval per grant and, over repeated
attempts, the full lifetime of an order. A worker that holds an
output cannot claim credit. A forged or broken answer earns nothing.
Test a valid path next to each refusal. Include two devices of one
member, a third unselected device, an unrelated member and a revoked
generation. Change each signed field, key, time bound and target.
Try a correct result before claim, a valid but unselected offer, a
third party delivering an exact
copy first and hanging up, simultaneous claims, a stolen reservation,
clock rollback, a lost
reply, stop during a partition, restart before acknowledgement,
reassignment after expiry, repeated result after revocation and a
controller returning a valid signature for the wrong worker.

Complete the four distinct tasks with both a combined installation and
two independent worker states. Compare live ledger, lease, case, audit
and eligibility records before and after. With only the owner, independent
audit stays pending. Record physical-host tests separately. A fixture
cannot establish independent people, an available GPU, or hardware
isolation. A correct signed digest does not prove where it was computed.

## 8. Exercise parameters and recovery cases

Use one disposable writer for the trial. Record the owner's independent
fingerprint comparison and local consent serial before an offer can be
registered. Keep the original admission and every veto, even those
committed within the same second. The writer orders registry changes,
including enrollment, reports, controller stops and revocation, alongside
the trial decisions. These are test-only records, never a live schema.

The injected reservation provider assumes two seconds of remaining time
for its fixed task. It holds a tentative slot for at most five seconds,
inside the offer window. It cannot reserve on behalf of a refused lease
or turn an expired hold into a grant. The accepted grant replaces this
short hold with its own deadline. Even a lost reservation retains the
slot until grant expiry or a committed result.

On a controller restart or ordinary transport outage distinguish
authorization to start from delivery of work already claimed. Fence all
unstarted authority. Require reconciliation before accepting anything.
A claimed worker with a saved proof may deliver within the original
deadline if its exact instance, offer, membership, stop revision, clock
and reservation all still pass. It cannot compute again. Uncertain time,
an intervening stop, suspension, local instance change, lost reservation
or revocation still rule out first acceptance. No rule here changes the
recovery of an already committed acknowledgement.
