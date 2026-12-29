# RFC-0019 — Stop work before releasing a GPU

**Proposal for managed execution.** Extends [RFC-0013 §4](0013-multi-machine-control.md#4-stop-outage-and-recovery)
and [RFC-0017](0017-local-stop.md). The local diagnostic, legacy
`hearthd worker` and its drain flag keep their existing behavior.

## 1. One owner of a physical slot

A worker starts closed. Before advertising capacity, its local supervisor
must have exclusive use of the configured physical pool. Start with one
GPU and one slot. The host identifies the physical pool independently
of profile names, device aliases, visibility indexes and reservation IDs.
An installation-local lock cannot exclude a different OS account.
A dedicated host requires exclusive administrative control and a lock
shared by all its managed profiles. An unverified mapping is unavailable.

A shared host also needs a trusted local arbiter. Bind its authenticated
reservation to the configured authority, pool, owner, device generation,
worker instance, reservation ID, increasing fencing epoch and hard expiry.
Bind the slot to a single attempt on assignment. Retain the fence across
restart. Check the entire binding twice, before inputs and under the same
local decision lock immediately before spawn. A different reservation,
owner, generation or pool is a loss, never a renewal. A new epoch requires
a new acquisition. Never extend or release someone else's reservation.

The arbiter must exclude other tenants through confirmed exit, even on
cancellation, expiry, host sleep or supervisor failure. A booking service
that can hand off a busy GPU must be paired with an independent enforcer.
A label, a free-memory observation or a successful reservation API call
alone is insufficient. If no such mechanism exists, decline shared work.
A worker that silently holds a slot can deny service. Retain a visible
quarantine and require operator reconciliation, never speculative reuse.

## 2. A deadline that can only be earned

All validity intervals are half open. Use checked integer milliseconds.
Require a trusted time sample with a known upper bound on clock error,
a boot identity and a monotonic clock. Separately require either exclusion
of suspend or an independent wake fence that blocks the executor before
any resumption. Invalidate every pre-sleep permit even for a short sleep.
An elapsed clock that includes suspend cannot order guard and executor
on wake. Reconcile the old attempt and require fresh authority.
Inability to establish these guarantees is a veto.
Take the earliest hard deadline across the reservation (on shared hosts),
lease, execution permit, local limits and consent. The permit is signed
for the exact attempt and valid for at most 60 seconds from issue.
The 45-second listing lifetime is independent.

At the trusted sample subtract from that deadline the sampled wall time,
the error bound and a positive shutdown budget. Anchor the remainder to
the sampled monotonic time. Include observation interval, scheduling
delay, worst allowed graceful wait, forced termination and containment
in the budget. Allow time for handback on the normal path. Guarantee
termination or independent exclusion of execution by the hard deadline
even if persistence, inspection or release acknowledgement stalls.
Those operations can finish later under quarantine. Refuse overflow,
missing bounds, or zero or negative remainder. The latest start or issue
time of all authorities must be at or before the sample minus the error
bound. At 100000 ± 500, a permit issued at 99800 is too early to use.
Example in milliseconds with
sample 100000, nearest expiry 145000, error 500 and budget 7000 gives
37500 remaining. At exactly 37500 elapsed, interrupt. A late observation
uses elapsed time since the sample, never the time since delivery.

The independent local guard owns the timer. It must not block on
network I/O, model output, the broker or a database writer. A repeated
permit cannot move the timer. Only a strictly newer authenticated
successor for this same uninterrupted attempt, observed before the old
cutoff with every authority still valid, can replace it. Recheck the
old cutoff after verification, at replacement. At equality interruption
wins regardless of when the update arrived. Reject gaps in the chain. A shortened reservation,
local limit or loss takes effect immediately, even with an old permit.
No message can revive an interrupted attempt. A clock jump, missed wake
fence or lost guard closes intake and triggers interruption. A host whose
independent containment cannot bound an orphan is ineligible.

## 3. Local decisions

Persist owner intent before acknowledging it. Serialize the final launch
decision with local stops. A guard must still interrupt without waiting
for that write. Preserve the highest emergency barrier through restart.
Record job, role, attempt, instance, device generation, stop ID and
barriers with the local lifecycle. Report each machine separately.

Acquire an inert execution unit first. Persist its immutable identity,
physical GPU and attempt before it can run. Arm independent containment,
then recheck stop, deadline and ownership at the execution boundary.
The veto must cover both a running unit and any outstanding start,
including a start delivered to a runtime after its client disappeared.
An ambiguous launch is contained and unconfirmed. A single asynchronous
`docker run --rm` or a parent waiting on a child cannot provide this
ordering. Reject any backend unable to fence a delayed launch.

| Observation | Before launch | Already running |
| --- | --- | --- |
| Owner closes intake or requests finish | Return unused work | Finish only inside the valid window |
| Only the broker goes away | Fence all unstarted work | Keep the existing cutoff, no renewal while disconnected |
| Reservation lost, inconsistent or unverifiable | Decline | Interrupt immediately |
| Cutoff reached, consent revoked, emergency or uncertain clock | Decline | Interrupt immediately |
| Local guard or supervisor disappears | Start closed | Independent containment stops work, retain uncertainty |
| Console exits or listing ages out | No new authority | No change to a valid grant |
| Replacement starts | New consent and grant required | Never adopt an old PID |

An intake or finish decision freezes the last applied permit of a
running attempt. No further renewal is allowed. It may still finish
and submit once in its existing window. An emergency, loss of binding
or other interruption supersedes that exception.

An interruption latches even if a normal exit races it. Discard partial
output. Serialize the controller's first acceptance with known vetoes
and revocations. A veto committed first defeats even a delivery already
in flight. Require a signed, final, uninterrupted local completion for
that exact attempt. Local interruption before that decision makes such
evidence impossible. Later local stops cannot recall a completed and
released delivery in transit. A retry of an already committed submission
can only recover the original acknowledgement. Neither acceptance nor
lease expiry proves physical release. Uncertain termination blocks
reuse. It neither proves a result was lost nor permits a second lease.

## 4. What counts as exit

* For MLX, retain the exact spawned child handle and sandbox through reap.
  Disallow descendants in the fixed runtime or provide verified containment
  for the entire tree. A signal sent, pipe EOF or parent exit alone cannot
  attest to an unrestricted tree. Bound grace by the remaining budget.
* For vLLM, bind a full immutable container ID to the local launch and
  attempt. Verify ownership before acting. Stop and wait for that ID and
  verify terminal state and release. A client exit, reusable name, failed
  inspection or ambiguous absence cannot establish termination. Preserve
  the existing pinned image, read-only mounts and network isolation.
* Persist the matched exit evidence before releasing the pool. Release
  exactly the bound reservation with its fence and reconcile an uncertain
  reply. Keep a durable block before spawn so a crash cannot free a slot
  merely because a file lock vanished. A missing exit, ambiguous spawn or
  lost handback is visible as unconfirmed. Carry quarantine across
  profile, device, arbiter and boot generations until reconciled.
  Do not signal by recovered PID,
  process name, GPU index or container name.

Distinguish unsent intent, broker intake closed, worker interruption
pending, exit unconfirmed, verified exit and confirmed handback.
An idle worker can confirm no start under its barrier if it proves
there is no unresolved attempt. A legacy intake response, timeout,
empty utilization reading or lost heartbeat cannot confirm an exit.

## 5. Acceptance

Test the table at one millisecond before, at and after each cutoff.
Duplicate, reorder and delay renewals across expiry, restart, emergency,
clock rollback, wake and a simultaneous launch. Contend across profiles,
replace a reservation with a different owner and lose a release reply.
Hold the state writer across expiry and delay a start past cancellation.
Verify that no model resumes first on wake or starts after revocation.
Show a fresh valid start after reconciliation alongside each refusal.
A false finish report must not free another owner's reservation.

On isolated hardware instrument startup, generation and scoring separately
with a fixed small model, a normal finish, a graceful drain and interruption.
Record decision, actual exit, handback, maximum observed delay and unknowns.
Keep an unrelated workload alive. In each phase stall the guard, lose the
supervisor and lose both. Require cessation or independent isolation by
the hard expiry and refusal to another tenant while unresolved. Include
control-plane failure and actual revocation while busy.
Three initial repetitions per phase can reveal
failures but cannot establish a hard upper bound. Require an independent
enforcement bound and measured support for each configuration before
offering shared capacity. Keep machine-specific evidence private.
Until a separate real assignment and accounting protocol is implemented
and reviewed, run these tests in isolation without production leases,
credit, publication or relays. Never promote RFC-0018 trial evidence.
