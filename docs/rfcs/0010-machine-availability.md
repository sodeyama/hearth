# RFC-0010: Showing available machines and assigned work

- **Status:** Proposal for the [invitation trial](../mac-invitation.md).
- **Requires:** [RFC-0009](0009-membership-and-invitations.md).
- **Extends:** [RFC-0008 §4](0008-work-between-guilds.md#4-the-way-of-a-shard). Does not change audit eligibility or lease accounting.

## 1. What a requester can learn

Today a lease request says which runtimes and primitives a member can run
and how much memory they offer. The broker keeps past offers for the audit
rule. Neither that history nor a count of open shards tells a requester which
Mac is free now or where their experiment is running.

There are three separate facts. Use separate records and labels.

| Record | Source | What it means |
| --- | --- | --- |
| Presence | A member opts in on a particular installation. Their broker relays the authorized fields. | Recently advertised capacity. It may have changed. |
| Assignment | The requesting broker granted a lease to a writer. The working broker confirms the matching installation started it. | Reserved work, then observed execution. Neither is a receipt. |
| Delivery | A broker durably saved the receipt and result. | The result can survive a restart. Audit, payment and publication have separate states. |

The worker talks only to its home broker. A remote requester sees only what
the two brokers may disclose. No public directory or direct connection to
another person's laptop is needed for this trial.

## 2. Presence

### 2.1 Consent and fields

Start with no advertisement and no audience. A member can opt in separately
for named recipients in the home Guild and approved peers. The home broker
may narrow that list. It must never widen it. A viewer must be a current
member within the agreed audience. A peer must be active before it can ask
on a viewer's behalf. The remote operator is necessarily a recipient. Explain
this before consent. A named writer must permit the intended requester to
resolve their name and key.

A presence record has the following fields:

* Its version, issuing Guild, intended Guild and viewer identity, an opaque
  installation reference scoped to that audience, and the member identity
  approved for display. A user-chosen alias is a label, never an address.
* A broker-issued generation, increasing sequence, observation time and
  expiry, plus the member's offer revision. The issuer binds these fields to
  the audience and the exact permitted payload.
* A state (`accepting`, `busy`, `paused`), slots offered and free, supported
  primitives and pinned runtimes. Optional fields are chip family, memory
  **offered** in GiB, and approved model revisions. A missing value is unknown.
  Do not infer memory from a chip name.
* Optional past work rate for an explicitly named workload, model revision,
  runtime, sampling settings, sample size and period. Compare like with like.
  A quote in NCU is a price. It does not rate a GPU. Never sum memory across
  machines or present self-reported numbers as a verified benchmark.

Omit serial numbers, hardware UUIDs, hostnames, network addresses of workers,
local paths, real names beyond the chosen public identity, input activity,
battery and exact schedules. Show a reason such as "waiting for AC power" only
to the owner. Use the minimum fields needed, even in logs. Publishing results
under an open license is a separate obligation.

### 2.2 Refresh and withdrawal

1. A signed member update goes to the home broker. It checks the binding to
   the enrolled installation, current membership, offer revision and consent.
   Reject a stale or duplicate sequence without extending expiry. Key the
   sequence by member, installation, audience and generation. A new generation
   requires a fresh authenticated enrollment and retires the old generation.
2. Each broker-side view is bounded to the permitted fields. A peer requests
   one viewer's view. Sign requests and responses under the negotiated
   version, binding the viewer, scope, timestamps and page, as in RFC-0008
   §4.4. The receiving broker must not recast it for another viewer. Neither
   broker can guarantee that a dishonest operator discards a copy it has seen.
3. Proposed trial limits are a refresh every 15 seconds, lifetime at most
   45 seconds, 8 KiB per record and 100 rows per page. Limit polls per viewer.
   Carry the original expiry through every hop. Never renew from a cache.
   Reject records from the future beyond the agreed clock tolerance. Use a
   local monotonic deadline capped by the remaining lifetime. On restart or
   a clock discontinuity request fresh state before showing availability.
4. On expiry, disconnection or withdrawal, remove the machine from available
   candidates. A paused machine may remain visible only by separate consent.
   A withdrawal advances the revision. Retain the highest revision through
   restart to reject a delayed update. Closing a peering drops its live view.
   If the network fails, remote displays may be stale until expiry. The local
   worker closes intake on a manual stop, independently of that display.
   Distinguish completing the current shard from interrupting the runtime.

An availability update is never a poll for work. It must not add an eligible
auditor, renew a lease, authorize a job or turn a worker on. A worker may also
contribute without being listed. A private invitation may identify that
member to a specific requester with their consent.

## 3. Follow a particular experiment

Only the requester, the assigned worker and the operators handling the job
need its mapping to a machine. Auditors receive the inputs they need under
the existing rules. Do not publish their names, sample selection, timing or
number to the writer. Filter all lists and details at the broker before
serializing a response.

For each shard show an attempt reference, work state, assignment alias if
permitted, and last confirmation time. Bind the attempt to one job, shard,
lease, member and installation at the issuing brokers. An alias must have a
stable meaning for that attempt even when the user renames a machine. Never
give a viewer lease credentials. Where disclosure ends, display the allowed
Guild or "assigned" and retain the internal evidence.

| Observed event | What the requester sees |
| --- | --- |
| Grant recorded, no start yet | Assigned, awaiting start |
| Matching start and recent progress | Computing on the permitted machine |
| Confirmation expires during lease | Last seen at the recorded time, assignment unresolved |
| Release or expiry before delivery | Waiting for a permitted writer, new attempt only under the original policy |
| Saved at the working broker | Sending, if the requesting broker has evidence of that state |
| Requesting broker accepts receipt | Received, verdict pending |
| Job closes | Count verified and failed shards. Wait for the artifact digest before offering a download. |

The provider's member credit follows a matched signed account entry, independent
of publication and escrow. A single machine can be free again while a previous
receipt still awaits a verdict. Report that pending obligation in the ledger.

Use the broker's current snapshot as the authority after a missed event.
Show who reported the state. A remote "started" claim may be false. Only
accepted evidence can decide a result and only the account can settle it.
An event is idempotent within the attempt. Ignore older revisions, a delayed
start after a release and progress from a previous attempt. Losing presence
never releases a lease. Losing a progress message must never create a second
lease. Older clients can continue to read the existing aggregate job status.

## 4. Tests for the trial

* With no consent, a stranger, a manually configured legacy peer and another
  member outside the audience learn nothing from either list or detail. The
  allowed viewer sees just the whitelisted fields. Test direct lookups too.
* Advertise without polling. The auditor count must not change. Poll without
  advertising. A valid offer still counts for the existing audit rule.
* Repeat a stale availability record after a pause, withdrawal, key change,
  restart and clock rollback. None restores availability. A fresh permitted
  update can. Check an outage long enough to expire every page.
* A silent worker loses its listing. A busy worker holding a lease keeps the
  lease until the normal release or deadline. A fabricated capacity record
  cannot override worker, budget, model or audit checks.
* Delay one start until a later attempt runs elsewhere. The earlier machine
  must not reappear. Reorder and repeat receipt, audit and payment events.
  Verify the UI against the broker snapshot after a reconnect.
* Fill a page with maximum-size records. Bound processing and continue to
  serve other viewers. The old CLI and jobs with no new fields keep working.
