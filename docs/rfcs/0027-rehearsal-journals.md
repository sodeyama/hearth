# RFC-0027 — Journaling an audited rehearsal

- **Status** Private two-store test protocol for [RFC-0026](0026-scoped-evidence.md).
- **Scope** Rehearse acceptance, auditing, accounting, retrieval and publication confirmation with test identities. No worker, external publication, transfer or production posting.
- **Requires** [RFC-0025](0025-scoped-budget.md), [RFC-0008](0008-work-between-guilds.md), [RFC-0006](0006-likelihood-audits.md).

## 1. Two local journals

Only an explicit RFC-0026 rehearsal signed by the requester can enter
these journals. Use an active offer, the authenticated caller and two
disposable controllers. Do not use a production controller, transmit
the journal over a network or reuse a dry choice as a grant. Compute
the rehearsal reference locally. Use it as the immutable identity.
Limit it to one choice, one home commitment, one accepted answer and
one final outcome. Never return fields from a private proof, including
the physical grant, to the other operator.

1. The provider checks the same live eligibility and issued budget
   as before. Match the enrollment, reservation, permit, trace, stop
   state, signed handback, declared runtime and fully checked answer.
   Persist the exact private proof and both signatures on the public
   statement before the home operator can accept it. Check the source
   of verifier labels locally. Keep the trial to inputs requiring no
   outside answers until that lookup is available.
2. Home independently checks the staged file, historical invitation,
   signatures and budget and rechecks current eligibility. Generate
   one unpredictable draw only after checking the whole output.
   Save the exact output, metrics, public proof and signed sample
   atomically. Reopen that record after a restart. A retry must yield
   the identical acknowledgement. A changed request cannot replace it.
3. Check each judge on the home side, including current membership,
   case, suspension and both signatures on that exact question. Keep
   only the first valid answer for each member and score slot. Journal
   votes in acceptance order. A duplicate assertion with different
   data is a conflict. Maintain the order in the face of concurrent
   votes. A tie-break requires a recorded disagreement first.
4. Persist every contributing vote and recompute the RFC-0026 decision
   from the full prefix. Do not turn a timeout, a one-sided record,
   cancellation, retraction or a provisional acceptance into verification.
   An unfinished case remains unverified. Never discard a prior decision
   or an earned score because a job was subsequently cancelled.

Each successful operation changes at most one journal and makes no
remote call in the transaction. The two controllers may stop and
restart independently. Avoid issuing fresh authority in recovery.
Repeated receipt lookups still require the original caller and exact
request. With incomplete evidence leave every dependent step pending.

## 2. Checked accounting

Only a terminal, independently checked verdict can contribute a posting.
Require complete evidence on **every** import. Derive the amounts from
the approved price and actual tasks. Pay the writer once for a verified
answer. For a refuted answer pay no writer amount. Include each deciding
auditor once at that auditor's actual scoring price. Record outvoted
contributors separately for review. Never charge the price of the
maximum sample when the accepted sample was smaller. A requester's
debit equals those credits. The provider-side credit for foreign work
is the writer amount alone. No personal balance, open case, production
escrow or peering configuration changes in a rehearsal.

Use a separate numbered history for each ordered pair of pinned operators.
Ordinals start at one. Bind every entry to the previous digest, starting
with 64 zeroes. Pin the original appointment, exact evidence, outcome,
amount and running total. Verify number, previous digest and recomputed
total when appending and importing. A gap must wait. Conflicting history,
rollback, repeated attempt or another successful answer for a verified
shard is an error. An exact retry of a committed entry returns its
previous result. Require an acknowledgement from the provider for that
exact entry. A failure after the home append leaves the history available
for redelivery. Signing an acknowledgement creates no second credit.

Standalone trial records have their own domain and format. Never append
one to an RFC-0008 account or use one to redeem a real obligation. Keep
existing accounts, deliveries, audit cases and publication holds intact.
Once home accepts an answer and draws its sample, keep that shard
out of selection for the rest of this rehearsal. This includes a
pending vote, an unresolved or refuted answer, and a posting whose
acknowledgement is still in transit. This trial does not support a
replacement after a verdict. A return releases the original physical
slot but cannot erase an acceptance. Before acceptance, a fresh
selection still requires every previous choice to be returned and
all ordinary retry limits to hold.

Rehearsal reservations still follow the explicit return protocol in
RFC-0024. A positive simulated result is never proof of physical exit.

Use version-1 records under `hearth/scoped/journal/TYPE/v1` with the
field encoding in RFC-0026. Use these signing payloads in order.

- `posting` (home signature): home domain and key, provider domain
  and key, ordinal (u64), previous digest, rehearsal reference, signed
  sample reference, vote count (u32), each ordered vote reference,
  outcome (`verified` or `refuted`), writer amount, one amount per
  vote in order, cumulative writer amount and posting time.
- `ack` (provider signature): posting reference and acknowledgement
  time. The latter must be at or after posting. No time may be in
  the future. Late import does not change a settled verdict.

Use RFC-0008 quote arithmetic and reject a positive amount that would
disappear in the sum. Never copy an amount supplied by a counterparty
without recomputing it. A typed public proof may disclose the deciding
home auditors to the other operator. Do not include those identities
in an eligibility refusal, public directory or publication.

## 3. Artifact and public evidence

Only the authenticated original requester may obtain an aggregate
answer. Verify its exact job, file and requester again. Check every
shard in index order. Require one verified contribution per shard,
original checked metrics and full matching bytes. Compute the
artifact digest over their concatenated JSONL bytes without recoding.
Reject gaps, extra shards, truncation, conflicting versions and
unavailable or different bytes. Stream or bound the aggregate.
A receipt alone is never a fetch.

Use a separate rehearsal publication state. Record the promised open
license, deadline, target, artifact digest and file path. Preserve the
collateral until independent checking. A signed report names a
specific revision. Use the time of the last required verified posting
as the completion time. Do not move the deadline on later retrieval.
Use the ledger terms from the original test policy with a separate
trial balance. No transfer goes to a production escrow. An independent observer must obtain exactly this
public file at the reported revision, verify public access, the promised
license and exact bytes, and sign its own finding. Use the existing
publication decision rule, including its grace period and retries.
An unavailable service may never count as confirmation or cause
forfeiture by itself. Do not mark a report verified by reading back
the submitted claim. A second observation cannot settle twice.

Only use isolated fixture observations for this trial. Label them as
simulated. Do not contact a public host or publish data as part of a
test. Real publication needs a separate decision by the requester,
fresh verification and an explicit deployment gate.

## 4. Isolated proof formats

For the RFC-0026 written statement use the RFC-0020 result byte
count, including the commitment framing and metrics. The raw output
hash covers the JSONL bytes only. For the artifact record use the
byte count of the downloaded file.

Use the same journal domain as section 2. Require a fresh signed
request for the exact operation. A listing or an inspection request
does not authorize fetching the output. Check the original home key
and signed review before reading a result. Use a lower-case 128-bit
request id, ordered RFC-0023 Account fields, bounded UTF-8 fields and
UTC milliseconds. A request is fresh for the same interval as a
scoped inspection. Never reuse the authorization to submit a report.

- `fetch` (requester) includes account, review reference, request id
  and issue time.
- `artifact` (home) includes review, output digest, byte count (u64),
  shard count (u32), time of completion, deadline, target, license
  and retrieval time. The digest covers the exact downloaded bytes.
  Return a receipt only when all checks succeed.
- `report` (requester) includes artifact reference, file path, revision
  and issue time. Require a safe relative path and an immutable
  revision permitted by the target. Keep the first accepted claim
  and its receipt time. Bound each trial to one revision.
- `observation` (pinned test observer) includes report reference,
  finding (`public`, `contradicted` or `unavailable`), observed
  target, path, revision, license and byte digest, then observation
  time. Missing evidence can only be inconclusive. Never vote from
  the requester's or an operator's key. Require fresh local evidence,
  explicitly provided by a fixture, when recording an observation.

The provider stores a private `window` signature with the exact
delivery. Its fields are the reference of the signed bid binding,
digest of the exact stored private proof bytes, digest of the private
source record, last heartbeat time,
start and end of the locally observed reservation, and recording
time. The private source record retains the authenticated enrollment,
original registered device snapshot, enrollment time, initial returned
delivery reference and signed handback. Hash its exact local bytes.
Pin all other observed fields to the matching machine, hold and
offer. Use this snapshot only to verify past evidence on import. It
can never replace a live reservation check. Keep this signature
private.

The trial uses pinned in-process test principals. Reject mixed
production and trial accounts. Keep observed bytes, private keys and
host identifiers out of public records. Repeated or out-of-order
requests must not extend the publication window or cause double
settlement.
