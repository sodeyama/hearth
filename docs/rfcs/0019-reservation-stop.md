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

### 1.1 Coordinating cooperating callers on one host

Keep a separate schedule and holds in the same private host database.
A trusted operator supplies the one directory and pinned shared pool.
Only install the schedule on an unused book. Record the mode with the
pin atomically, in a format older readers will decline. Reopening a
book must neither install a schedule nor reset one. A missing schedule
in that mode is an error. Existing unscheduled books keep their current
enforcement requirements.

Only a trusted authority can write this schedule. It supplies the
authenticated holder separately from the proposed terms and supplies
trusted time and the required shutdown margin. Reject mismatches,
insufficient time, reused tickets and non-increasing epochs. Serialize
competing grants, even across processes. One grant blocks all others
until returned. There is no extension. An old request or reply must not
change the next grant.

Keep the clock sample that issued the booking. On a scheduled host the
first claim and each live read must follow that sample, including
observations after the scheduler reopens its database. Compare the wake
generation, monotonic and wall times and the overlap of possible offsets
as for an execution window. A new wake generation or inconsistent clocks
prevent use of the old booking. Preserve it for cancellation and return.
An older schedule without the sample must remain unavailable. Checking
the reported generation cannot by itself block an executor on wake.

Check the exact open grant inside the transactions for taking a hold
and starting its unit. Check again before disclosing inputs. Observe
the assignment from the same grant and the hold's unique attempt and
unit. Cancellation, deadline expiry, loss of observation or missing
state must prevent further use. Have the guard stop a running unit on
loss. None of these events is evidence of exit.

For the local schedule, preserve the booked shutdown margin at
the last input decision. Check both local clock samples around
the controller decision against the same signed initial permit.
At each sample the earliest possible time must cover issue and the
latest possible time plus the booked margin must precede expiry.
This applies even when the physical booking ends later. A sample
with a wider error interval can close the gate. A later sample with
a smaller error cannot repair that observation in the same decision.

The driver still applies the original execution window and any
stricter cutoff. Neither of these local checks extends a permit,
opens the gate without the other checks, releases the reservation
or allows execution of an allocation-only assignment.

Cancellation before any hold can retire the ticket only in the same
transaction that excludes taking a hold. Otherwise keep the grant
blocked, even across restart, until the authority matches the entire
receipt to a recorded exit and return for this hold. Accept a certified
non-start as well as a confirmed exit. A replay of the exact return
may report the same outcome, never release another ticket.

This gate accounts for cooperating callers of the pinned authority.
It cannot authenticate a local user, discover physical identity, exclude
other OS clients, or fence a second installation with a different root.
Test these transitions in isolation. Do not treat the schedule as the
enforcer, expose it to workers, or enable sharing on its evidence alone.

### 1.2 A physical NVIDIA pool in the isolated writer trial

Limit this profile to a trusted host with one whole NVIDIA GPU. The
operator supplies its full UUID and an independent inventory of the
host. Require exactly one entry matching the pin, in the form `GPU-`
and 32 lowercase hex digits in groups of 8, 4, 4, 4 and 12 separated
by hyphens. Reject zero, ordinals, partial IDs, partitions, aliases,
ambiguous inventories and unknown mappings. A device replacement
requires new enrollment. Never derive the pin from a job or a reply.

Derive the 32-byte physical pool ID as SHA-256 of a signing payload
under `hearth/pool/nvidia/v1` with one field, the 16 decoded UUID
bytes in display order. Share only the pool ID with the private home.
Keep the UUID local. Other profiles, accounts, sockets and reservations
on that host must resolve the same hardware to the same pool. Put all
cooperating profiles under one operator-controlled book for that pool.
Missing authority, an ambiguous prior hold or another active grant
blocks assignment. A new profile cannot reset that book.

Require the pin to match the signed pool before preparing the managed
writer. Use the [full UUID](https://docs.docker.com/engine/containers/gpu/)
for the single device request. For these units use the payload in
§4.2 with domain `hearth/container/gpu-binding/v1`. This separates a
pinned run from an older observation without device checks. Keep the
pin with the binding through recovery. At each inspection require one
request for that exact ID, count zero, GPU capability only and no
extra options, devices or device rules. A mismatch makes custody
unknown, including at handback. Never fall back to device zero.

Keep ordinal selection for the legacy worker and separate calibration
probes. A matching request confirms the engine's configuration. A host
still needs independent exclusion, a check of actual GPU use and a
confirmed release under §1. No new public field or intake path follows
from this profile.

### 1.3 Excluding a second trial on the same Linux host

Before reading inputs for a held ticket in §1.2, claim its physical
pool in the host network namespace. Bind a non-listening local
datagram socket to an abstract name derived solely from the pool ID.
Keep it open until the return is confirmed. A second process with
another profile, another book or even another private directory in
that namespace must fail to claim the same pool. A process which
preempts the name can deny service. It cannot authorize a start.

The operator must also provision a single private state directory for
all cooperating trials. Record an exclusive, durable marker for this
pool before admitting work. Include the exact ticket commitment.
Hold the original file open. An abandoned marker blocks reuse even
when the socket is lost. Keep it for operator reconciliation on any
uncertain exit or return. Never infer permission to remove it from a
dead process, an elapsed timeout or the absence of a socket.

Check the original book, pool, ticket, attempt, unit and recorded
receipt before clearing the original marker. If scheduling is enabled,
also require the exact acknowledgement from §1.1. Never unlink a
replacement or clear the marker from another book. Keep the socket
until the directory update is durable. A grant in a separate book
cannot by itself authorize a start.

The socket and marker only coordinate participating callers. They
cannot exclude a process ignoring the protocol, a different network
namespace, a lost state directory or direct access to the GPU.
The host still needs the independent enforcement in §1.

### 1.4 Observing an outer allocation during an isolated trial

Keep the local reservation and the outer GPU allocation separate.
An operator may connect a trusted, read-only observer of an existing
allocation to one private Linux trial. The observer can veto the trial.
It cannot authorize work, extend a local deadline or release a resource.
No worker, broker message or experiment can name an observer command.

Before the trial the operator independently pins the authority, host,
account, allocation ID, allocation generation, single physical pool,
start and end. Verify the mapping on the host. Require one whole GPU
and a local reservation entirely inside that interval. Reject an
unknown, inactive, shortened or replaced allocation. Activation of
a different allocation always needs a new trial. Never infer the
physical mapping or a shutdown guarantee from a scheduler listing.

Use a private channel to the operator. Send one fresh challenge at
a time. The observer must query the authority after each challenge.
Do not accept cached answers. Match the entire pin and challenge.
Bound each success to 800 ms from the **request**, using local elapsed
time. A reply cannot bridge an expired interval. Missing, late,
malformed or inconsistent evidence latches a veto. A blocked query
cannot hold up a stop. Check before booking, before input, at launch
and during execution. Count the extra interval in the shutdown budget
alongside the local monitor, sampling and exit confirmation.

Keep the outer allocation through independently verified exit and local
handback. For a marker-only scheduler test observation loss by stopping
the feed after corroborated GPU use. Never withdraw its exclusion while
the worker runs. A live allocation check and a successful stop on feed
loss do not prove safe handoff after actual revocation. That test
requires a scheduler which retains custody until confirmed exit.
Keep shared intake disabled.

### 1.5 Cancelling a subordinate allocation while retaining the host

An operator of a dedicated test slot can run a separate allocating
process inside a longer host reservation. This exercises revocation
through §1.4 without returning a busy GPU to the host scheduler. It
has three distinct authorities: the host scheduler, the subordinate
allocator and the trial book. Never pass cancellation, grant or release
authority to the model, its inputs or the observer. Limit the exercise
to the fixed isolated writer. Keep the host reservation active through
the entire exercise, including reconciliation between trials. Observe
the host reservation afresh alongside each subordinate check.

Pin the subordinate terms in §1.4 to the parent, host, physical pool,
test account and a fresh identity and generation. Make its interval
strictly interior to the host reservation and require the full local
ticket to fit. The allocator must serialize admission across processes.
Keep one durable occupied slot for this physical pool. A restart, a
lost reader, a cancellation and a deadline leave the slot occupied.
Never recreate a missing ledger on resume. A second test account must
be refused before and after cancellation, even across a reopen.

Distinguish a timely explicit inactive reply from lost observation.
Count it only after a live observation of this grant, on a fresh
challenge with all original terms, inside both freshness intervals.
Preserve that diagnostic when the reader drops. A late, malformed,
wrong or missing reply also closes the gate but cannot establish
revocation. Neither reason can reopen the gate or establish exit.

For a revocation trial, first corroborate actual activity as in §5.
The operator then commits cancellation to its own allocator, before
the observer reads and returns that state. The trial cannot claim this
case from a timer, an early refusal or a local cancellation. Correlate
the operator's persisted decision with the local observation, engine
exit, client check and exact return. Require a successful test process
and independent host and pool checks before retiring that allocation.
Record uncertainty as occupied. A later test account can start only
under new terms and must be able to finish normally. Late cancellation
and return attempts for the previous grant cannot affect it.

These are separate test principals under one operator. This exercise
does not certify isolation between OS accounts, unauthorized access
to the device, safe revocation by the parent scheduler, or execution
on wake. It adds no production grant, intake or payment path.

#### 1.5.1 Evidence of an interruption in the exercise

Do not infer why work stopped from a late reply, a signal number or the
observer's first look at a stopped container. Report a confirmed
withdrawal only when all of the following hold.

* The operator has recorded activity, committed the decision and reread
  the same grant. The bound watcher accepts the inactive reply and latches
  it. Distinguish the time it accepted that reply from the operator's
  earlier notification or decision. A closed channel cannot supply one.
* A sample that sees this refusal reaches the independent stop guard.
  Attribute the interruption only to the sample that first vetoed a
  running unit. Exclude competing stops, invalid clocks, expired deadlines,
  missed monitor checks, a driver already seen to have exited or an
  unsuccessful interrupt. An observation still in flight when another
  reason wins cannot retrospectively change the decision. Diagnostics
  never defer an interruption or authorize execution or return.
* Compare times from the same host and clock. Keep the recorded engine
  finish time separate from the first terminal observation. Check
  monotonic order locally as well as wall time order. Require the
  decision, accepted refusal and guard stop to precede actual exit.
  Treat an ambiguous order as unconfirmed. A valid local handback has
  its own logical clock and cannot by itself prove that order.
* Finish collecting the engine and GPU observations before failing a
  trial for loss of its feed. Keep the exact terminal record, identity
  of the execution unit, local reservation and verified return in a
  fresh private directory per attempt. The operator must be able to
  read them again after the test process ends and match them to the
  exact allocation, local receipt, host and activity. The test does not
  retire a slot. Missing or inconsistent evidence stops the exercise
  until independent reconciliation succeeds.

Use the same evidence of execution, exit and return for a subsequent
normal completion. No stop claim is valid for that completion. Do not
store model outputs, private keys or operator credentials with this
record or publish machine-specific evidence.

#### 1.5.2 Recovering a lost retirement reply

Use a private ledger for one operator, parent and test pool. A missing
response from the subordinate allocator can mean that the transaction
committed or that the allocator lost the request. Keep the host
reservation. Do not issue another grant or retire a different unit to
find out which happened.

For newly provisioned ledgers bind a distinct format to the parent
so earlier readers reject them. Preserve existing ledgers in their
original format. Never add a history to one on reopen or treat its
last retirement time as a receipt. Use the original private evidence
and operator reconciliation for those ledgers.

In the new format, keep one immutable confirmation per retired epoch.
Commit the confirmation and the transition out of occupancy together.
Require the prior binding, cessation and handback checks, including
independent operator confirmation. Bind the record to the parent,
epoch, exact grant, complete return and time of that confirmation.
Check that the intended writes took effect. Missing or inconsistent
current state must block a new grant, including a free marker without
its matching confirmation. A clock change, deadline or reopen cannot
supply a missing record.

Offer a local, read-only lookup of the confirmation time for the
exact grant and return. Preserve it after a new grant and after a
later retirement. Never call the confirmer, change occupancy or
touch a successor in response to that lookup. A repeated retirement
attempt cannot release anything twice. Missing, inconsistent or
unreadable evidence leaves the caller uncertain. A positive lookup
only reconciles that past decision. It is no proof of present
availability or exit of another unit.

Keep this evidence in the trusted operator's directory. It is not
a portable receipt or authorization, and cannot hold the host
scheduler's slot after the parent ends. No host may enable shared
execution on the strength of the test allocator.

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

### 2.1 Local reservation observations during an attempt

The host can provide a veto to a fixed runner without putting a booking
service or filesystem operation on its timer thread. Start with a hold
in the host book. After binding it to work, persist the exact attempt
and unit before opening a monitor. In this trial the attempt is the
reference of the signed grant, which commits to its attempt number.
Require an observation of that grant, unit and exact reservation from
the same host after binding. Check the real reservation and exclusive
pool again. Each live response must explicitly match all three, on
top of the original pool and registration checks. Never tag an older
reservation-only response with a new grant. Bind one source and one
timer reader to this single run.

The reader is an additional veto only. It cannot
authorize launch, replace either decision in §1, extend a grant or
attest a return. Never substitute a different monitor for a lost one.

Use a positive maximum silence agreed for that host, no larger than
the shutdown budget. In the timed runner require maximum silence,
sampling interval and confirmation time together to fit strictly inside
that budget. Account for scheduling and interruption on that host. A refresh queries the enforcer away from the
timer thread. Reject a different root, pool, ticket, authority, owner,
device, instance, generation, epoch, start or end. Validate the source
clock against the original hold and its own history as in §2. Publish
a freshness deadline relative to the trusted sample time. Never anchor
it to arrival. Clamp to the original reservation cutoff including the
worst clock error and shutdown budget. Replaying a sample buys no time.
Apply that limit independently of signed permit renewal. A new permit
cannot extend a reservation. A current observation cannot extend a
permit. Lost authority, an anomalous clock or a dropped observer
latches a veto.

The timer checks both the last deadline it accepted and the current
publication without waiting on the observer. A fresh observation must
be applied before the previous deadline. Even if a later value has been
published, the timer cannot skip an expired observation interval.
Pin each accepted freshness limit to the local timer as well. A frozen
sample cannot buy an extra interval. Check this limit immediately
before starting work and after observing exit, even for a successful
result. Waking at the earlier of the interval and the next limit
suffices when the host meets its shutdown budget.
A producer returning after a stall cannot undo an interruption. A
reader that loses its wake fence stops. The signed execution window,
local limits and emergency stop continue to apply independently. This
extra observation cannot prove that the host prevents wake before
revalidation, or that another tenant cannot acquire a busy GPU.

Test loss, stale and repeated samples, changed terms, clock jumps, a
dropped source and an observer blocked through expiry. Include a real
fixed runner, a local store under contention, refusal to reuse a hold
and a fresh acquisition after an independently confirmed exit.

### 2.2 An unresponsive local clock during an MLX run

In the isolated MLX path the thread that owns the driver must be able
to stop it without another call into a stalled source of time or local
authority. Retain the last pre-spawn cutoffs on that thread. A successful
launch or a fresh reading cannot restart the original permit clock.

Keep the exact local execution window from the check before fetching
inputs through the final launch decision. A staged request cannot use
a replacement window even if its limits, reservation and permit match.
An implementation may bind a process-local reference during preparation.
Do not serialize it, accept it as proof or use it to extend a permit.
Attaching the first reservation observer to that same window between
preparation and launch remains possible. A shorter limit must shorten
the original time available as well. A new timestamp on a frozen
sample does not restart the preparation interval.

For every stop, measure the confirmation allowance through the
observation of exit. An exit first observed at or after this limit
is unconfirmed for this attempt. Keep the hold until reconciliation.

After spawn, a separate reader answers one request at a time. It never
owns the driver, its open input, confinement, return authority or
a result channel. Neither a second request nor an unsolicited response
can be in flight. Stop asking for readings on cancellation, timeout or
loss of the reader. A response after the deadline cannot be used, even
as the last observation of an apparently successful exit. A stuck
reader may remain in its callback until that callback returns. Do not
wait for its thread to end before stopping or reporting the driver.

For the trial, budget up to 250 ms per local read. This is a refusal
threshold, not an estimate of hardware latency. Count that interval
in addition to observation silence, the guard interval and the entire
exit confirmation allowance before admitting an MLX attempt. The sum
must be strictly smaller than the shutdown budget. Bound a read by
the earlier of that threshold and the previous accepted deadline.
Check the emergency latch during the wait at least as often as the
guard interval. Neither the reader nor the guard can extend an
expired interval. Keep the same requirements for repeat observations,
timely exit confirmation and a separate reservation handback.

Exercise loss of an initial reading, a stalled read during load,
generation and scoring, a late read after exit and emergency stop while
waiting. Include a slow but live reader, an unrelated process and an
unconfirmed exit. Keep the input pipe open while the reader is stalled.
This test assumes a schedulable custodian, a nonblocking child handle
and an awake OS. A suspended custodian, a frozen host or a driver
outside its containment still needs independent host enforcement.

### 2.3 Diagnosing a managed worker before sharing

Offline worker diagnostics describe the configured mode and the evidence
the installed control path can use. A reservation setting, a control
pairing, a platform match and a successful private rehearsal cannot prove
physical exclusivity. Do not contact a scheduler, inspect unrelated
processes or run a test job during this check.

In the worker check returned by `hearth doctor`, expose
`managed_execution` separately from control registration and service
health. Report the configured `reservation` mode, `supported`, and the
following prerequisites.

| Field | What the installed path would have to establish |
| --- | --- |
| `exclusive_pool` | Every managed profile maps to the same exclusive physical resource. |
| `wake_fence` | Suspend is excluded or the executor cannot run on wake before revalidation. |
| `shutdown_bound_ms` | An independently enforced upper bound exists. An observed maximum cannot supply it. |
| `handoff` | A shared arbiter excludes the next tenant until a verified return. |

For the present control-only build, set `supported` to false. Report
`unverified` for checks without proof and null for the missing time
bound. For handoff use `not_applicable` on a dedicated host,
`unconfigured` when no mode was selected and `unverified` on an external
reservation. A dedicated host still needs local exclusion, protection on
wake and a shutdown bound. Keep the existing intake and blocked reasons.
An incomplete unpaired profile should request missing worker restrictions
before suggesting a pairing. Pairing never clears the execution decision.
In the offline command catalog expose `worker_diagnostics_version` with value `1`.
This is a read capability only.

### 2.4 An independent limit inside each fixed driver

In the isolated, single-permit trials, arm a one-shot process timer in
each fixed driver before importing the model libraries. This covers a
driver that has already received its input when both the control process
and its local guard disappear. Keep the outer container ceiling in §4.2,
the host timer, the reservation reader and the separate exit checks.
The legacy worker and its input format remain unchanged.

The host alone supplies a fixed 16-byte prefix on the private input pipe,
two unsigned big-endian u64 nanosecond cutoffs. Use the host clock
(`CLOCK_BOOTTIME` on Linux or `CLOCK_MONOTONIC` on macOS) followed
by Unix time. At the final guard check translate the original anchored
permit cutoff, including any earlier local limit and the shutdown margin,
into both clocks. Read both clocks before computing the remaining
duration. Neither delayed startup nor time in the input pipe can add to
it. The observation freshness timer is a separate, renewable veto.
Never derive this prefix from a model, a job parameter or remote input.

The fixed launcher reads the prefix once, before the existing JSON line.
It requires both clocks to agree on a positive remainder of at most
60 seconds within a small sampling tolerance. Use the shorter duration.
Reserve an arming margin, restore the default alarm action and unblock
the alarm. Arm the real-time interval timer once, check both clocks
and the remaining timer again, then run only the built-in driver.
Missing input, unsupported clocks, excess delay, a prior timer or an
inconsistent reading must prevent entry into the driver. Never accept
a second limit or select a program from the input. No renewal in this
trial can extend the one-shot limit.

Test expiry before input, stalled input, inconsistent clocks, a normal
short run and a blocked driver with no guard left. Keep the pipe open
to distinguish timer expiry from EOF. For a container, reconcile the
exact unit separately after losing the original engine observation.
A process alarm can fail to end GPU activity, be delayed by sleep, or
be affected by a library changing the signal disposition. It supplies
neither a wake fence nor a host shutdown guarantee. Missing confirmation
retains quarantine. Do not enable intake based on this timer.

### 2.5 An additional Linux suspend observation

For the Linux trial take an independent observation before booking.
Keep the local boot ID and the successful suspend count from
[the kernel](https://www.kernel.org/doc/Documentation/ABI/testing/sysfs-power)
private. Bracket a suspend-inclusive clock with two active-clock
readings. Bound acquisition time and compare the possible offsets
with the initial interval. Check the boot and suspend observations
around the sample. A different generation, incompatible clocks, a
rollback, an overlong read or missing data vetoes this run permanently.
Require a fresh observation and new authority for another run.

Recheck before inputs, before launch and while the driver is running.
Use the existing bounded sampler. The driver's independent deadline
must survive a blocked observer. This observation can notice a wake
after it happens. It cannot order the guard before the executor at
wake or certify the wall clock. Keep shared intake closed.

### 2.6 Operator observation of a local host

Provide `hearth managed host-check [--samples N] [--json]` as an
explicit, read-only check. Keep `doctor` offline as in §2.3. Accept
2 through 600 samples, default 2, separated by a nominal 100 ms.
Report `host_observation_version` 1 in the complete help. Success
means a diagnostic was produced, including when data was unavailable.
Read no profile, key, scheduler state, GPU inventory or model. Open no control or network connection.

On Linux, observe §2.5 and the kernel's advertised sleep modes at each
step. Accept only a bounded list of distinct, known sleep modes. The
absence of a mode in this list cannot establish exclusion of sleep.
Treat missing, ambiguous or changing evidence as inconclusive. Include
the initial acquisition in the timing checks. Stop the series at the
first failure. A delay of 250 ms or more between completed observations
is a sampling gap even if the epoch and clocks still agree. The
threshold is a diagnostic refusal threshold, never a shutdown bound.

Report the requested count, accepted count and maximum observed gap
in milliseconds, together with a result of `consistent`, `unavailable`,
`inconsistent`, `sampling_gap` or `unsupported`. Include only recognized
sleep mode names. Do not echo raw inputs, boot IDs, suspend counters,
clock offsets or host paths. Outside Linux return `unsupported` for
this particular probe. Do not infer anything about other runners.

Always report `managed_intake` and `supported` as false, with the
exclusive pool, wake fence and handoff unverified and no shutdown
bound. No number of consistent samples changes these fields. Test
an interrupted observer in isolation. Distinguish the suspension of
a diagnostic process from an actual host sleep and wake.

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

### 4.1 Private stop evidence

The owner sends a stop as in RFC-0015. Keep that API compatible. Its
acknowledgements cover intake only. Separate the counts on every screen.
Preserve an unknown denominator until the home broker freezes the set.
For example, if two devices close intake but only one supplies verified
cessation, show intake 2/2 and execution 1/2. Track handback separately.
A verified idle barrier counts as cessation with no start, never as an
observed process exit. Never retry a mutation from a viewer.

For managed work, pin a host enforcer key for the physical pool during
local provisioning. It is distinct from the broker, all accounts, the
control key and every execution key. Reuse of a host key for another
pool, conflicting registrations or missing authority leave the device
unverified. The enforcer can attest cessation but cannot issue a grant,
submit a result, unlock a device or affect NCU. It could withhold evidence
and block a pool. Retain that block. A dishonest host can lie about its
own hardware. Require independent enforcement as in §1. Do not infer an
enforcement guarantee from a key or enable a host on this evidence alone.

Use RFC-0020 §2 encodings and the same bounded, strict signed envelope.
Keep these private to the device, its home and its owner. Bind a stop to
the following fields, in order, hashed under `hearth/managed/barrier/v1`:

1. Home domain, controller key, member ID, member key, device ID,
   generation, pairing digest, execution key, host key, physical pool
   digest and worker instance ID from trusted registration.
2. Stop request ID, exact remote revision and mode (`intake`, `finish`
   or `emergency`). A v1 remote request means intake only.
3. Grant reference, attempt and reservation commitment for the one
   outstanding attempt. For idle use empty, zero, empty. Freeze that
   attempt transactionally with the stop. Preserve an unconfirmed old
   instance even on replacement. If the home cannot identify the entire
   set of outstanding work, withhold verification.

Use two records for an observation. The execution key signs
`hearth/managed/cessation/v1` with the barrier reference, current local
barrier, stage, exit digest, handback digest and observation time. The
host key signs `hearth/managed/attestation/v1` with the cessation
reference and attestation time. Verify against trusted frozen values
and signed records, never an authority named by a reply. Require
acknowledgement of at least the requested revision, a local barrier no
lower than the frozen minimum and times from the stop through the
controller's observation, in order. Never substitute a later stop ID.
Advance only on consistent evidence. Keep the original records.

| Stage | Exit digest | Handback digest | Counts |
| --- | --- | --- | --- |
| `interrupting`, `uncertain` | empty | empty | Neither |
| `exited` | matched exit or no-start record | empty | Execution |
| `returned` | same exit | matched conditional release | Execution and handback |
| `idle` | barrier with no unresolved work | empty | Execution, no handback needed |

Require both signatures even for idle. The host checks the original
durable evidence described in §4 under the local launch lock, including
outstanding starts and every alias of the pool. Idle requires the idle
binding and an empty book under that barrier. Returned requires a bound
attempt. Never reopen a slot or accept a result from the display record.
A new report cannot replace a confirmed digest or reverse a terminal
state. A notice of interruption is not evidence that execution stopped.
Missing records, stale generations and the display and control protocols
alone contribute no verified cessations.

### 4.2 Local container custody

On a dedicated trusted engine use a local Unix socket independently
pinned by the host guard. No job or remote service may select the
engine, image, command, labels or mounts. The enforcer must control
all starts, restarts, renames and removals. The engine alone does not
provide that exclusion. Without it never enable managed execution.

Keep the vLLM digest, fixed driver and isolation settings of RFC-0007.
Use [create](https://docs.docker.com/reference/cli/docker/container/create/)
to prepare an inert unit with no restart or automatic removal.
Cap the fixed driver at 60 seconds in the single-permit trial. That
extra runtime ceiling cannot replace the host's earlier absolute
cutoff or the independent enforcer. Set
`org.hearth.binding` to the lowercase SHA-256 of a signing payload
under `hearth/container/binding/v1` with the raw 32-byte physical pool
ID, reservation commitment and grant reference in that order.
The reservation includes the host enforcer and fence. Retain the
full 32-byte container ID from the create reply in the existing
durable unit field. Only that ID in 64 lowercase hex characters
can identify a container in an engine request. Disallow prefixes,
aliases, translated names and an all-zero ID.

Match engine, ID, binding, pinned image, isolation, no restart and
expected state at every transition. Before releasing the start fence
require the durable ID and a fresh local authorization. Attach using
[start](https://docs.docker.com/reference/cli/docker/container/start/).
The command's process and pipes are independent of the container.
An uncertain start cannot be issued again.

On interruption latch the veto first. Check ownership again before
signalling that ID. Accept terminal evidence only if
[wait](https://docs.docker.com/reference/cli/docker/container/wait/)
and two matching
[inspections](https://docs.docker.com/reference/cli/docker/container/inspect/)
agree on an exited unit with no live process and a definite exit code.
Preserve start, finish, exit status and out-of-memory flag. Record
SHA-256 of a signing payload under `hearth/container/exit/v1` with
full ID in lowercase hex, image reference, lowercase binding label,
exact engine start and finish timestamps, exit code as one byte and
an out-of-memory byte (zero or one) in that order. A zero exit on interruption
does not convert the attempt into a success. An inert unit can be
retired without claiming a process exit only if the host has fenced
every delayed start and observes that it never ran.

Persist evidence before removing an exited unit. Limit local cleanup to
non-forced removal of that same unit after a final check. Require a
positive matching acknowledgement. An ambiguous reply, missing unit,
timeout, ownership mismatch, disconnected engine or still-present
process leaves the reservation quarantined. The authority must
separately confirm the release of the physical GPU before handback.
Run engine requests away from the guard clock. Keep an independent
deadline and containment barrier even if one request never completes.

#### 4.2.1 Attaching a single fixed driver in an isolated trial

Apply §2.2 also to the container clock. Pin the original clock bounds
before input preparation, the selected permit, task, grant, host pool,
reservation, engine and inert unit through the final local checks.
Allow exactly one start attempt from that preparation. Require a
confirmed created state before entering the start fence. Under that
fence require the same durable unit, an unchanged exclusive host and
a current local decision. Arm an independent veto and engine observer
before spawning the attached start client. Do not wait on the engine
under a controller or reservation transaction.

Treat a delayed start as outstanding. Until running is confirmed and
input authorized, the assignment has not started. On the pinned engine
observe the transition to running. Serialize a second live local and
controller decision with opening the input gate. Keep it closed on
intake stop, finish, withdrawal, disconnect or uncertainty before that
point. A running but unfed container still requires confirmed exit.
Quarantine ambiguous ordering. Never reissue start.

On veto, loss of either observer, premature client loss or cancellation
of the caller the independent guard must latch interruption, close
input and pursue termination and confirmation including a possible
late start. Retain quarantine if it cannot exclude one. Blocked pipes
cannot confer success or release authority. After a veto use §4.2
even when the client reports failure first. Bound input delivery and
output capture by the original clock, with only bounded draining of
already produced output after observed exit.

For success require an intact attachment, a successful client exit,
the expected bounded driver output, a completed guard and matching
corroborated normal engine exit. Retain the latter independently of
output validity. An interrupted, failed or uncertain run yields no
usable output. Require durable evidence before removal and a separate
physical handback. This trial supplies neither an operating system
wake fence nor protection against an independent engine administrator.

### 4.3 Capturing a private intake stop

For the isolated owner queue in RFC-0020, use the home transaction
that first accepts the RFC-0015 stop. Derive the complete ordered
target list from that stop. Resolve each pairing and enrolled host
from the controller's own records. Recheck local authority and the
connection between the execution key, pool and worker instance.
Include the highest known local barrier at the time of the stop.
Never select an attempt by its current lease deadline. An expired
grant with no proven return still occupies its original pool.

For each target, pin either the unique outstanding grant and its
reservation or an idle candidate. A candidate alone proves nothing.
Withhold the entire execution snapshot on any ambiguity, including
an unregistered target, a legacy active lease, unresolved dry work
on the same hardware, or an outstanding grant for another instance.
An unavailable snapshot must not turn a valid stop into a refusal.
A duplicate request or later pairing cannot populate, extend or
replace a snapshot. Keep the original intake targets on every retry.
Never backfill snapshots from the state of a later queue.

Store the barriers privately at home. Authenticate them with one
version-one controller signature over the following payload using
RFC-0020 §2 field encoding. Use `hearth/managed/stop-set/v1`, the
acceptance time in milliseconds, the number of targets (u32), then
each barrier digest followed by its local floor (u32) in ascending
device ID order. Require 1 through 64 distinct devices, the original
owner, request ID, revision and intake mode. Verify the signature
against the pinned home key and every original target before use.

Keep each observation and its home receipt time. Use §4.1 and append
only a valid transition, at most four per target. A byte-identical
retry of an earlier observation returns its prior disposition and
cannot roll progress back. Reject new attestations for a revoked
registration. Retain confirmed history for an old generation. A
returned report additionally requires the actual signed handback
of the same grant already recorded in the assignment store. Match
the exit digest and handback reference. Never infer a return from a
report, a closed lease or a new grant. A read must replay the signed
records, including the times and transitions. Incomplete evidence
must never add a confirmed exit.

This is an internal evidence path. Do not publish an upload endpoint
or grant an execution key access to an owner session. In particular,
device polling does not manufacture the two attestations. The owner
can inspect historical counts under RFC-0020 §3.4. No proof or count
has authority to start, unlock, release, charge or pay for work.

### 4.4 Recovering an unsent return observation

In the isolated owner trial the worker can retain an observation of
a confirmed handback in the protected host book. This changes neither
the two signatures in §4.1 nor the home acceptance rules in §4.3.
It adds no network operation, polling service, enrollment or release
authority. An observation can arrive before intake acknowledgement.
Saving it locally is not that acknowledgement.

Read the frozen barrier, floor and stop time from the pinned home
while connected. Hold them for this exact stop. Do not select a
barrier by the newest revision or by a reusable device name. On an
interruption, reconcile the signed handback separately. The worker
and enforcer can produce a returned report once their own evidence
is complete. The home cannot accept this report until both the
intake acknowledgement and the matching handback have reached it.

For a first local save require the same enrolled host, authority and
protected directory, no current local hold, an exact signed assignment
under the member plan and policy, an observed exit or verified no-start
with delayed launch fenced, a confirmed handback in that book and both
signatures for the frozen barrier. A never-started attempt can omit
the unit only when the book has no unit. Verify
the event order, floor and references including the original grant,
reservation, attempt, unit, exit and handback. Serialize the final local
checks and the insert with new acquisitions. Save at most one immutable
returned observation per barrier. Reject a conflicting copy. An exact
repeat never reopens an acknowledged entry.

Keep the following only in the protected book. Use bounded strict
records for the barrier, floor, stop time, original poll and disposition,
handback and sealed proof. Never copy a private key, dataset, manifest
or model output into this queue. Partition it by execution key and
verify the entire original host on every read. Keep separate records
for distinct stops involving the same attempt.

On reconnection, try one pending observation before ordinary output
retries. Do not require its acceptance before proceeding with handback
reconciliation and result delivery. A finished attempt needs an accepted
result or an explicit surrender even after expiry. A pending report
must never block these steps. Retry on the next pass. Take at most one
entry per call. Start with the oldest for this host and rotate past
refusals so later stops remain deliverable. Validate the stored
bytes, signatures, clock and local receipt again. Reconnect only
to that pinned home. Submit
the original proof through §4.3 without holding a local transaction
across the call. Only a direct success from the matching home, including
its exact duplicate disposition, can mark those same bytes as delivered.
Recheck the local record before marking it. Even after device revocation
the home may acknowledge an exact historical duplicate. It must reject
any new evidence for that registration. If the response or local
commit is lost, resend those bytes. Never synthesize a fresh signature.
If the home refuses, retain the pending record and report uncertainty.

These are historical retries. A later acquisition cannot change or
erase a saved report. A replacement device cannot adopt it. Missing
evidence, a local marker or the number of pending items says nothing
about current use of the GPU. Never free a grant, confirm execution,
enable intake, or account for a result from this queue alone.

Test early delivery, state writer failure on either side of acceptance,
reopening both stores, simultaneous callers, changed proof or receipt,
the wrong home, generation and pool, and recovery after a lost response.
Include separate stops on the same grant, a fenced no-start, a later
acquisition, a revocation and one other device still unconfirmed.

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
For the cancellation trial require evidence of actual GPU use before
withdrawing the grant. On a single NVIDIA device bracket a positive
utilization sample with two observations of the same compute clients.
Match their host PIDs to the exact running container and their full
UUIDs to the pin. A different process, ambiguous output, unavailable
counters or a timeout leaves the test inconclusive. A client list
alone only shows that a process opened a GPU context. Bound the wait
and still interrupt and reap the test unit if observation fails.
Do not report cancellation during computation for an early startup
interruption. Check for remaining compute clients after confirming
the exact exit and before returning the trial slot. Keep the board
quarantined on uncertainty. A quiet sample cannot authorize release.

Three initial repetitions per phase can reveal
failures but cannot establish a hard upper bound. Require an independent
enforcement bound and measured support for each configuration before
offering shared capacity. Keep machine-specific evidence private.
Until a separate real assignment and accounting protocol is implemented
and reviewed, run these tests in isolation without production leases,
credit, publication or relays. Never promote RFC-0018 trial evidence.

### 5.1 Reading a phase calibration

Treat a calibration log as an operator observation. A report made
offline from this log has no signing or release authority. Keep
ordinary completion and drain separate from the nine interrupts.
Require one complete fixed-runtime test, three rounds in phase order,
and the additional stop request in the last round only. For the
container case, match each marker to a distinct unit and require
a confirmed outcome. Reject truncated or mixed runs.

Preserve the measured interval from phase signal to local confirmation
for each sample. Keep the largest observed interval separate from
any independently enforced bound. Do not infer utilization, physical
exit time, reservation release or scheduling eligibility from the
timing report. Omit raw unit IDs, model data and arbitrary log text.
The report stays private and must never be an admission input.

Keep loss of the input pipe, simultaneous supervisor and timer
loss, an unresponsive parent, and a stalled clock in separate MLX
observations. Each requires all three phases repeated three times.
For a stalled clock preserve the delay until the blocked read
separately from the interval from that read to confirmation. For
the other losses measure from the phase signal to reaping and
require zero output bytes. Do not pool intervals with different
starting points. These runs cannot qualify a configuration.

## 6. Authority at admission

A reservation observer, operator report or exported availability count
cannot be an enforcement mechanism. In addition to the checks in §1–5,
bind the enforceable host policy, its validity interval and the assignment
protocol version to the chosen configuration. Changing the driver, pool,
arbiter, wake protection, boot epoch or shutdown bound invalidates that
qualification until checked again. Never derive an execution grant from
a control enrolment, a successful rehearsal or a machine label.

For launch and input separately, require a fresh authenticated decision
on the exact attempt. Serialize controller authorization against stops,
checking current enrollment, consent, order generation and stop revision.
The local guard must check the same binding, latest local barrier, epoch,
deadline and remote revision before consuming a single-use authorization.
An earlier stop or missing answer blocks that transition. Neither a grant
nor the 250 ms test round trip in RFC-0020 §3.5.2 can authorize it.
Reject a backend unable to fence an outstanding start as required by §3.

Only a running attempt may keep its existing cutoff after loss of the
controller. No unanswered renewal can extend it. A local veto still
applies immediately and the independent cutoff remains binding. A new
allocation cannot reuse a previous epoch.

For a shared host, demonstrate the exclusion of the next tenant at the
outer arbiter itself. Retain the parent reservation throughout a child
revocation exercise. An expired booking that leaves the old process
running while another owner can reserve the GPU fails this requirement.
Even an accepted logical result or a locally empty client list cannot
substitute for the matched exit and handback. On ambiguity quarantine
the physical slot and keep the separate job record available for recovery.

## 7. Reserving for an isolated admission

Implement §1.1 with an additional, explicit intent mode for the
RFC-0020 §9 rehearsal. Use only disposable test pools. This protocol
coordinates cooperating callers to one authority. It neither excludes
other host users nor supplies any of the physical proofs in §6.

### Intent before grant

Install only on a pristine shared pool in an immediate transaction.
Write a distinct `scheduled-v3:` pin that old readers must reject.
Never infer this mode from a table or silently convert an existing
book. Check for the schedule, usage ledger and intent history on open.
Keep the v2 schedule and unscheduled cases unchanged. Disable direct
v2 grants and direct claims in the new mode. Reject unknown versions.

Authenticate the holder separately from the proposal. The authority
prepares proposed ticket, epoch and exact terms without a side effect.
Before asking it for a grant, commit the following on the same host
ledger that serializes bookings and claims.

* New random intent ID and the exact proposed reservation under §1,
  including the pool, arbiter, holder, epoch, ticket and interval.
* Approved admission digest, first positive receipt, order reference,
  job, execution offer, policy digest and profile revision. Check these
  against the original signed proposal, current policy and owner. Bind
  one fixed runtime and a positive minimum time estimate for one shard.
* Trusted time sample, required shutdown margin and applicable local
  budget. Check that the interval fits both the signed authority and
  local time and usage limits. Retain the original evidence for review.

Require a single open intent across all holders. Reject duplicate
tickets and non-increasing epochs even after abandonment or a refusal.
Never charge a pending request as a grant. Count every granted interval
once even if unused. Keep history after closure.

Use an immediate transaction at the authority to read the intent,
authenticate the same holder and decide on the exact proposal once.
Only a live intent can create a booking. Require the same wake
generation, consistent clocks, current local limits and enough time
including the shutdown margin. Reload the original reservation from
the authority before a claim. Bind the exact intent through the first
hold. Check the RFC-0020 §8 worker conditions before use. Do not make a network
call under a host database transaction.

### Serialize local cancellation

Within this disposable book the authoritative stop is a cancellation on
the exact booking, serialized with claim and poll recording in immediate
transactions on that book. Before a grant, use the serialized abort.
The worker needs all the existing local checks. The enforcer must
confirm a live hold, the approved time estimate and the exact pending
dispatch in this transaction before endorsing it under RFC-0020 §10.
The endorsement and the execution signature must both be saved before
the poll is available for transmission. A committed cancellation blocks
any later first poll. If the poll record won, retain it for lookup.
Never initiate a second send after a stop, including one delivered
between recording and receiving the answer. This serialization covers
only the test authority. It does not establish a physical stop bound.

### Reconcile without starting

Read the exact intent after a timeout or restart, even before a hold
exists. An unreadable authority, missing or inconsistent evidence,
different holder, uncertain dispatch or expired grant is never proof
of a free physical slot. Do not run or reissue work to find out.

| Observed state | Permitted reconciliation |
| --- | --- |
| Pending at the authority | Abort only by writing an irrevocable no-grant decision serialized against the first grant. A late grant must fail. |
| Granted but unclaimed | Cancel that exact booking under the authority lock. Refuse any delayed claim. |
| Claimed without a poll | Cancel future use and prove never started, then obtain and record the exact handback and acknowledgment. |
| Poll recorded, reply missing | Recover only the same signed decision. Keep the slot quarantined until that decision is saved. Do not record an exit or return it early. |
| Task assigned | Retain the original attempt, policy, lease and reservation. In this version, close the controller attempt only with a matching never-started handback and surrender. A timeout alone cannot close it. |
| Closed | Resolve the old evidence idempotently. Never change a newer holder or advance its epoch. |

Recover the decision before recording exit on any hold with a poll.
For a grant store its raw reference as the attempt on that hold in
the same transaction as the decision. Require it on every subsequent
exit or return. For waiting or refusal there is no attempt. A local
stop, expiry or restart may not prevent this binding for reconciliation.
Never infer a negative answer from an absent controller record, even
if the poll was recorded but never reached the controller. Quarantine
does not delay stopping a process.

Keep the physical reservation and logical assignment separate. A booking can
be cancelled without proving that a claimed process stopped. A verified
handback alone cannot erase a controller attempt. Refuse a new intent
until all required decisions are reconciled. No authority in this
rehearsal can grant general permission to run a model.
