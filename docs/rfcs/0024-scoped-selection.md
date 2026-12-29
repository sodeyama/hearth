# RFC-0024 — Selecting a willing provider for a scoped shard

- **Status** Isolated authorization and allocation trial.
- **Requires** [RFC-0023](0023-member-rosters.md), [RFC-0020](0020-managed-assignments.md) and, for two operators, [RFC-0021](0021-signed-introductions.md).
- **Limits** [RFC-0011](0011-scoped-assignments.md) §4 and [RFC-0008](0008-work-between-guilds.md) §§4–7 still apply.

## 1. Whose decision is it?

The requester controls which members may write. Each writer controls
which machine may do so. Both operators can narrow these decisions.
With no current affirmative decision at any one of these points, wait.
A listing, a legacy agreement or an ordinary poll is never such a decision.

This trial can stage a signed job, find an eligible route and record an
exclusive choice without letting a worker fetch private inputs, run a
program, sign a legacy receipt or earn credit. Use two disposable Guild
databases in one process for cross-Guild tests. Do not send production
requests or activate a link by copying an origin from a document.
Do not attach these trials to a production account, runner or remote
transport until the evidence and accounting rules in §6 have been
implemented and reviewed.

## 2. Records

Use strict version-1 records and RFC-0020 field encoding under
`hearth/scoped/TYPE/v1`. Use UTC milliseconds with half-open intervals.
Use fresh 128-bit random IDs in lowercase hex. A reference is the SHA-256
of the signing payload, as in RFC-0023. Check the identity and key of the
expected signer independently. Reject unknown fields, wrong roles, a
future issue, a changed pin or a changed decision.

A requester who wants to stage a file signs a separate `stage` statement
over the RFC-0023 review reference, request ID and issue time. Require
the authenticated caller to be that requester at the pinned home Guild.
Allow at most 60 seconds to stage it. Read the original signed manifest
and review again in the transaction. A copy can recover the same
staging decision but cannot replace another file, start work, withdraw
a prior request or reset any attempts. Recheck current membership and
the approved runtime set. Reject an identical job ID with conflicting
evidence. Require explicit withdrawal to close the job to new choices.

Keep one signed copy with the home broker. Index its writer accounts
for lookup. Before returning data, verify the original document and
membership again. Filter by the entire authenticated account before
counting, ordering and paging. A cursor orders visible job IDs. Never
expose a database row number, private enrollment information or the
size of another person's queue. An unlisted caller sees the same answer
for a job they know and a job that does not exist. A listed account
alone does not entitle its holder to any outputs, progress or the work
of other writers. Use separate tables and explicit operations. No old
list, lookup, manifest, artifact, progress, worker or peer route may
serve staged jobs.

## 3. Local and bilateral authority

Only consider a specific requester, job and member. Derive a route with
the exact RFC-0023 review reference, requester Account, writer Account,
one approved runtime and the active relationship reference. Require
a writer on the signed roster. For neighbors, establish the relationship
by hashing the ordered invitation and both acknowledgement references
under `hearth/scoped/relationship/v1`. Validate that exact active transcript
against both saved records at each decision. Refuse an identity that
looks like a home member under RFC-0008. For a local member require
the same exact home Guild and use an empty relationship. Do not fall
back from one case to the other.

The writer signs a fresh, job-specific willingness statement on the
route. Each required operator separately signs a decision naming
that statement, its issuer, a finite positive per-shard NCU ceiling
and a validity interval. A local route uses one operator signature.
A peer route requires both. Validity must fit inside the writer's
window of at most 15 minutes. Revoke any of these decisions locally
without needing the other side. Do not honor an old decision after
revocation, suspension, expiry, stop, loss of pin, closure or replacement.
Changing the writer requires a fresh route and consent, even if another
member shares the same equipment.

Keep the exact private host choice on the provider's side. Bind it
to the signed willingness statement, agreed workload, current
installation, physical pool, memory offer, controller stop revision,
local barrier, consent revision, approved execution runtime and a
single slot. Require the member's signature on this choice and a
fresh RFC-0020 execution-key offer bound to it. Require the enforcer's
matching reservation and a fresh poll from that execution key.
Check the private registration, current status, 45-second presence and
operator policy again before selection. Recheck the same immutable
facts and the local owner's current decision immediately before any
input access and again at launch. Neither operator may act as that
local guard. Keep private machine information out of all home-side
records of a foreign writer.

## 4. Selection

Check the named candidate or the finite automatic set only. Reject the
requester as writer in this protocol. Apply existing work priority and
debt ordering within the willing set only. A listed member can decline
or wait. A missing match never permits a local substitution, a score
assignment, a legacy lease or another hop. The first eligible poll for
a shard may win. Competing polls must be serialized. Check the signed
mode, slot, runtime, model, memory, applicable refusal, stop, time,
membership and operator limits in the transaction. No transaction
may span a network call.

Keep an exclusive, durable choice for one shard and attempt. Bind
it to the staged job, approvals, selected writer, runtime and a
fresh attempt ID. Give the provider only their own choice and the
terms they must validate. Bound each use by the earliest applicable
deadline. Do not let silence, cancellation, an expired display, a
timeout, a process exit or the loss of a reply clear the choice.
A provider may refuse a late answer without launching anything.
Separate a signed authorization to try from evidence that a host
actually started. A dry selection cannot stand in for launch evidence.

## 5. Replacement and endings

Keep an old attempt blocked until its exact disposition is verified.
A matched negative ending requires the provider to check RFC-0020
handback and surrender evidence. This includes the enforcer's proof
of physical release, or proof the unit never began, and the execution
key's confirmation of abandonment. The working operator signs a
return referring to the exact outstanding choice and the outcome,
without exporting the host identifiers. Authenticate it before
reopening. Bind any repeated operation to the original confirmation.
An interrupted named choice can only return to that person. Automatic
selection can use another listed and willing member. Recheck cooldowns,
cases and all caps. Never replace a completed delivery with new work.

A lost reply can keep a slot occupied. An operator may delay a negative
ending. A dishonest writer may make an offer they never honor or
submit broken answers. Preserve the outstanding obligation, reject
unconfirmed or mismatched returns and apply independent audits. A
lying operator can conceal local events. Signatures attribute its
statements but cannot certify actual equipment or compel liveness.

## 6. Checks before enabling work

Keep the trial gated separately from a runnable grant. The next
protocol must bind the logical choice to a compatible account proof
and an independently checked result. Count eligible auditors and
reserve the writer quote and required scores per RFC-0008, enforce
both limits and cases, and preserve obligations through publication,
cancellation and disputes. Require a separate proof linking every
delivery to its authorized attempt, verified bytes and audit decision.
No ledger message or user-facing verdict follows from selection alone.

Test one and two controllers, the same identity on many machines, a
requester and a stranger polling first, an unavailable named member,
a stale automatic choice, old and unknown protocols, a one-sided
decision, a stop between choice and launch, an obsolete reply after
restart, a missing or different handback, two concurrent claimants and
multiple attempts to return a delivered shard. Compare visible lists
and direct reads against all older routes.

## 7. Interoperable payloads

Use the prefix in §2, length-prefixed fields and big-endian numbers.
An Account encodes its RFC-0023 fields in order and a Guild encodes
domain and broker key. Absolute times are signed 64-bit milliseconds.
Use binary64 bit patterns for validated finite positive NCU ceilings.

| TYPE | Signer | Ordered fields |
| --- | --- | --- |
| `stage` | Requester | Review reference, operation ID, issue. |
| `close` | Requester | Job ID, stage reference, new operation ID, issue. |
| `relationship` | Digest only | Invitation reference, initiator acknowledgement reference, recipient acknowledgement reference. |
| `willing` | Writer | Review reference, requester Account, writer Account, runtime, relationship, unique offer ID, issue, expiry. |
| `decide` | Operator | Willingness reference, issuer Guild, per-shard NCU ceiling, issue, expiry. |

A signed close follows acceptance of the matching stage. Apply the
same one-minute freshness bound. Keep its tombstone and refuse to
restage a closed file. Zero operation and offer IDs are invalid. Every
time an implementation authorizes live work, re-read the original
signed evidence at admission and verify present eligibility too.

## 8. Queries and provider records

A route reference hashes the willingness and home decision references
followed by a one-byte tag (0 for absent or 1 for present) and the
partner decision reference when present. Use the §2 prefix and the
type `route`. A writer and both operators can each end a willingness
locally. A refusal names the original willingness, the signer's public
key and its issue time. It survives restart and terminates all decisions
derived from that willingness. Only a freshly signed willingness with
a different reference can restore eligibility. A refusal never returns
a reservation.

| TYPE | Signer | Ordered fields |
| --- | --- | --- |
| `inspect` | Requester | Account, operation (`list` or `show`), cursor or job, fresh operation ID, issue. |
| `refuse` | Writer or either operator | Willingness reference, signer key, issue. |
| `machine` | Writer | Route reference, RFC-0020 Host, memory GiB, consent revision, local barrier, controller stop revision, issue, expiry. |

Authenticate a query under its own account within a minute, in a
session for that same account. For a list, use an empty cursor or the
last returned job ID. Return at most 64 rows and offer the next cursor
only if there is another visible job. For a direct read, require one
exact job ID. A requester can still inspect a closed job. Validate its
signed close if present. One member's signature cannot authorize
another session, another cursor or another operation. Do not forward
these local requests or expose them as bearer capabilities.

Keep the four non-time integer fields in the machine decision at u32 width.
Enforce at least the requested memory, positive consent revision and the
exact local and controller revisions, including zero for the initial
barriers. A signed machine choice starts no earlier than both decisions.
The offer's policy digest is the machine reference. Nest validity in
this order, from outside in, and check it at each use.

1. Writer and all required operators.
2. Signed machine, then signed offer.
3. Enforcer hold, then a poll issued less than a minute ago.

Reconfirm an active local switch and compare the locally pinned machine
and live revisions against that decision. Do not let the incoming file
supply its own trusted installation, keys, stop state or current choice.
A private hold binds at least the requested memory and at most the amount
offered on that machine. Keep broker, member, execution and enforcer
keys separate, including the other listed members and operators. Use
RFC-0020 IDs and signing payloads for offers, holds and polls.

## 9. Durable offers and dry choices

Use the following isolated two-store protocol. One operation changes
allocation state on only one side. Read the other store within a local
ordered pair of locks. Make no network call while holding either lock.
A committed offer without a choice occupies the provider slot only.
A choice with a lost confirmation occupies the shard until the signed
return reaches home. An operation whose caller lost the reply can
return the original record. A replay conveys no new permission.

| TYPE | Signer | Ordered fields |
| --- | --- | --- |
| `bid` | Provider operator | Route reference, fresh opaque bid ID, issue, expiry. |
| `binding` | Provider operator (private) | Bid reference, signed poll reference. |
| `choice` | Home operator | Stage reference, bid reference, job ID, shard (u32), attempt number (u32), fresh lease ID, issue, expiry. |
| `release` | Provider operator | Bid reference, choice reference or empty, outcome (`no_start` in this trial), issue. |

1. Under both sides' current approvals, register the offer at the
   provider. Store the operator-signed bid together with the private
   request and a signed private binding. The execution poll commits to
   the hold, offer and machine. Never send this binding home. Enforce the physical pool fence across both queues, the
   device and owner concurrency limits and one use per reservation,
   offer and poll. A repeated request may only recover the same bid.
   An earlier epoch, even after return, cannot create another bid.
   Do not export execution evidence. Limit the bid to a minute and
   intersect that with the consent, poll, presence and hold deadlines.
2. Only the home operator can choose a shard. Verify the other side's
   exact, outstanding, live bid. Include only approved routes, and
   use the existing balance plus aging rule for competing jobs. Break
   ties by submission time and job ID. Pick an available shard under
   §10. Start at attempt 1 and add one per replacement.
   Serialize with competing claimants. One bid corresponds to at most
   one choice, even after return. Recheck all deadlines and live local
   authority. Remember the exact home decision before reporting it.
3. Check the same conditions again whenever interpreting the choice as
   current. An old signed choice can be recovered as historical evidence.
   This protocol does not issue a runnable RFC-0020 grant, so a local
   machine may only report `no_start`. Require a signed enforcer
   handback with the bid reference in the grant field, the exact
   reservation and an empty unit. Require the execution key to sign
   surrender of that bid and handback. The observation follows the bid
   and any choice. Keep the private proofs. A finished or interrupted
   report belongs to a different protocol with launch evidence and
   cannot release a dry choice.
4. Sign one release at the provider after those checks. The choice
   field may be empty only when the home store has no choice for the
   bid and cannot make one after the provider transaction. Require the
   home operator to verify a matching nonempty release before allowing
   a subsequent choice for a held shard. Repeat delivery after restart.
   Neither expiry nor withdrawal implies a release. Honor negative
   evidence after expiry, withdrawal and member suspension. A local
   release cannot start a new attempt.

Clamp the choice to the earlier of both sides' limits, including the
bid deadline. Keep all terminal records. Duplicates must agree with
the original operation and signer. No field may contain a device-key
digest, controller target, provider-side log position, pool, reservation
or physical-machine pseudonym on the home side for foreign work.

Pin each operator and member to the exact active record. A controller
must check its own current configuration, administrative authority and
time on every admission. A stopped or stale device, missing local
switch, rollback in observed time or manually substituted agreement
is ineligible. Staging and withdrawing a proposal do not change the
ordinary worker queue, its audits or any member's balance.

## 10. Ordering and backoff in the trial

A writer is allowed to consider one explicitly selected job at a time.
When the provider proposes more than one willing offer for the same
slot, check each candidate completely before ordering it. Prefer an
eligible local job. Order eligible remote operators by the provider's
balance under RFC-0008. Within each home queue use the requester balance
and the waiting time under RFC-0002. These preferences never alter the
signed set. Use the member's canonical ID for retries across machines.

Keep the RFC-0002 preference for shards with fewer failures. Use shard
index only to break a tie. A dry return is a relinquished attempt. Do
not hand an occupied shard to anyone, even on expiration. Hold off a
writer after two returns of that shard in an hour or after the job's
per-worker failure limit in that hour. Honor the smaller of both
operators' limits. Cap the contribution of any one member to a shard's
failure count at the per-worker limit. Do not apply a single-worker
exception in this trial. The broker cannot establish that an unreachable
partner has no other eligible members. Keep a job waiting when every
listed writer is excluded. All counters use persisted events, including
those recorded before restart.

The home operator checks the entire original chain before accepting a
return or selecting a previously occupied shard. Archive the active
invitation with the signed decisions at selection. Do not use a
subsequent invitation to interpret a previous choice. The provider must
also check that the enforcer proof belongs to the exact signed private
bid binding. An omitted, changed or contradictory record stalls that
shard. An abandoned poll without a choice does not consume an attempt.

## 11. Provider consent on one installation

Keep the latest offer immutable within a consent revision. Scope this
ordering to one enrolled execution key. A switch between personal
and roster work requires a newer revision just like a replacement
within one queue. Do not permit either counter to go backwards. For a
new choice, check both queues' history in the locked provider store.
Recheck the active offer reference at the machine independently.
Replacing consent can prevent a launch but never frees a reservation.

At the machine require a separately obtained presence time less than
45 seconds old, an exact approved offer and the original reservation
interval. The hold must fit inside that interval. Clamp all use to the
earlier presence deadline from the two observations. A newer signature
alone cannot advance an earlier bid deadline.

## 12. Advancing a private poll

A single willing worker may ask its own provider to advance one job in
the isolated trial. Use one exact offer, poll, private reservation and
the applicable signed [operator limits](0025-scoped-budget.md). The
worker never specifies a shard or an attempt number. Keep this a local
library operation. No new message, external peer endpoint, service,
device enrollment, execution authority or ledger transfer follows.

Each call handles a single candidate from the willing set in §10. Do
not scan another member's jobs, infer consent from an advertisement,
substitute a writer or forward an unsuccessful request. Independent
authorized workers can race on a job in automatic mode. The home
serializes their choices. Named mode still admits only that one member.
Do not infer that two machines correspond to two distinct voters.

Use the existing poll identity for recovery, not a new batch number.
Verify the job, selected member, pairing, host, current offer, local
permission, reservation and both operators' terms before creating a
new bid. For local work require only local terms. Reject mismatches
before storing a new bid. With no eligible shard, wait without reserving
a new slot. Repeat the availability check when choosing. If another
worker wins in the meantime, retain the original bid until its exact
no-start return. An existing bid must be recovered before testing
whether any *other* shard is available. A previously returned bid
cannot produce a choice.

At the provider, record one final disposition for each accepted poll.
Key it by execution key and poll ID. Store the original provision and
the two ordered terms references. Use the home terms first, then the
provider terms or the empty field for a local route. Apply the usual
field encoding. Never send these private bindings to another guild.

* For a bid, extend the private binding with these two references.
  Sign the bid reference, poll reference and terms references in that
  order under `hearth/scoped/binding/v2`. Persist it atomically with
  the first bid. Do not reinterpret a v1 binding as a bounded poll or
  vice versa. Recheck both signed terms against the saved references
  on replay, choice, assessment, preparation and commitment. Existing
  §9 bids retain their original format and independent procedure for
  supplying terms at assessment. Recovery and return remain available
  without selecting a shard or granting new authority.
* With no available shard, the provider signs the poll reference,
  terms references and decision time under `hearth/scoped/wait/v1`.
  Store that observation and advance the reservation fence together.
  This consumes the poll, offer, reservation and epoch across queues
  without occupying a shard, provider bid slot or budget. The worker
  must still reconcile its unused local hold. Include the waiting
  offer in device ordering and stop floors. A verified repeat of
  this poll can only wait, even after another machine returns work.
  Require a fresh signed offer, hold and poll for a new decision.
  A mismatch, invalid or stale authority is a refusal. A failed
  transaction leaves no decision. Never consume an unauthenticated
  poll on behalf of another device.

Reapply live authority on every transition. Use the same durable
boundaries as §§9–11 and RFC-0025. The provider admits a bid. The
home chooses at most one shard and attempt. The provider prepares the
budget and the home commits it. Never hold both write transactions
across successive operations. Recheck the signed limits in the
selection transaction too. No step may extend an earlier deadline.
Never do network work or call an arbitrary participant in a transaction.

Distinguish waiting without a bid, a bid without a choice, a choice
without confirmed budget and a verified trial commitment. Expose only
an aggregate reason after the authorized assessment, never names or
balances of auditors. If the reason changes during the budget decision,
return an inconclusive decision for the chosen shard. Do not turn a
temporary refusal into a claim that a previous reservation was freed.
Only a fresh successful response including a commitment can proceed to
the [separately signed rehearsal](0026-scoped-evidence.md). Even this
is not a grant to run on the machine.

A caller can go silent or lose an answer after any durable transition.
Keep the original holds. Retry with the original material and resume
that same attempt, without a new selection or second charge. If a retry
is no longer authorized, refuse it and retain the existing exact bid
recovery and no-start return path. Do not interpret errors as evidence
that a worker or a slot is free.

Test a named worker against a first poll from a stranger, two eligible
workers competing on the last shard, reservation loss, a changed limit,
a restart after each step, insufficient auditors and a successful retry
with sufficient eligible auditors. Validate the trial commitments and
both journals again on paired runs with the roles reversed.
