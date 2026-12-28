# RFC-0017 — A local stop that survives a restart

**Local control · extends [RFC-0013 §4](0013-multi-machine-control.md#4-stop-outage-and-recovery)
and [RFC-0015](0015-private-devices.md)**

The owner at a machine must be able to stop its supervised slot while
disconnected, with no broker login or running console. A device report
that says intake is closed cannot establish that a process exited.
This step covers local control and a single bounded process check.
Managed compute, device evidence and settlement remain disabled.

## 1. Durable decisions

Keep one increasing barrier per worker profile in the owner's private
store. Every new stop saves its mode and a 128-bit request ID before
replying. A repeat under the same ID and mode observes the first decision,
even after later changes. Refuse reuse for another mode. Keep the effects
of a local veto independent of the current enrollment, service instance,
remote connectivity and the member credential.

| Local operation | Effect |
| --- | --- |
| Intake | Refuse earlier requests and cancel unstarted work. Report closure as soon as committed. |
| Finish | Also track the one already started process to its exit. Pending until confirmed. |
| Now | Latch an emergency lock. Interrupt only a process owned by this supervisor. Wait for evidence of its exit before reporting completion. |
| Unlock | Require the exact current lock at the machine. Advance the barrier again. Never start work. |

A later intake or finish decision cannot soften an emergency. A further
emergency replaces the unlock token. Refuse a stale unlock. A remote
intake stop advances the local barrier once on durable observation. A
remote command, a configuration approval, a delegated edit and an
ordinary service restart cannot unlock a machine. A local unlock cannot
undo a remote stop. Preserve pending acknowledgements through restart.

Only a trusted account at the machine can use `hearth sharing`. No
socket for a delegated setting or job view exposes these operations.
An agent with the same OS account as the owner is *not* isolated.
A local stop needs neither a member key nor a current registration.
Service shutdown and an emergency are separate operations. The local
terminal emergency confirmation requests both in one transaction.
Exiting the terminal alone has no effect on either.

## 2. One supervised process

Before accepting a request and again before launch, check the exact
supervisor instance, profile revision, stop barrier, emergency lock and
operation state. Serialize launch with decisions in the local store.
A stop that wins the race prevents the launch. If launch wins, preserve
the process handle and apply the requested mode. Never signal a PID
recovered from a database or selected by name. A stop may affect only
the managed process of that exact worker. Preserve other workers,
controllers, legacy commands, system services and unrelated processes.

Only a fixed, non-forking child is eligible in this trial. Wait for the
owned child to exit and reap it, including on supervisor shutdown or
failure. A queued request belongs to exactly one instance. On recovery
abandon it and never restart the check. Keep missing process evidence
explicitly unconfirmed. A new supervisor cannot attest to the exit of
a process it never owned. A new instance always starts with intake off.

## 3. Exercise the boundary locally

`hearth sharing check` asks a running worker to exercise its one slot.
It is an explicit, local, bounded diagnostic. The request carries the
current instance, profile revision, barrier and a fresh request ID.
It cannot choose a program, arguments, environment, data path, manifest
or result destination. Use the supervised Hearth binary to validate a
built-in dry-run manifest, streaming the input through a private pipe
over several heartbeats so that an operator can interrupt the check.
Bound the input and lifetime. Closing the pipe ends the child's input,
even if the supervisor disappears. The validator launches no descendants.
Do not generalize this guarantee to a model runner or container.

The check works entirely locally. It never opens managed intake, reserves
a GPU, accepts a Guild lease, publishes anything or alters credit. Check
states are local observations. Only an explicit fresh check may run
after an intake or finish stop. A locked machine refuses all checks.
External work still requires reviewed grant evidence, independent
verification and local resource controls. The ordinary `hearthd worker`
and its `--drain` flag retain their existing behavior.

## 4. Acceptance

Use a disposable Guild with two isolated worker stores. Rehearse an
unreachable controller, an old request after a stop, replacement of the
supervisor, a repeated emergency, a stale unlock, and a stop between
queue and launch. Test the permitted case alongside each refusal.
Exercise graceful completion, interruption, loss of the console,
recovery of a pending report and an independent process on the same
machine. Inspect the actual child and check that no job lease, receipt
or credit appears. A diagnostic establishes process control only.

## 5. Recover without taking over another worker

Capture the canonical store directory, installation, profile and
supervisor instance at activation. Open reporting and diagnostic state
only through that binding. Recheck the active instance before sending
a periodic report and when committing the response. Changing the path
in the environment, a parent symlink, the backing store or the active
instance cannot transfer authority to another installation.

Enqueue only while a live supervisor of this exact instance holds its
claim and advertises the local check protocol. Reject a fresh-looking
row from an older build or a crashed supervisor. A check requires the
binding, barrier and current admission window again at launch. A
subsequent emergency stop can interrupt only the child handle owned
by this supervisor.

Before spawning, acquire a nonblocking exclusive file lock in the
private store, scoped to this worker profile. Keep it in the fixed
validator via an inherited standard descriptor. The supported local
filesystems must preserve the lock across descriptor duplication
and process creation. See the [macOS flock manual](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/flock.2.html)
and [Linux flock manual](https://man7.org/linux/man-pages/man2/flock.2.html).
Refuse a new check and emergency unlock while a previous validator
holds that lock, including after a supervisor crash. Never signal an
old PID. A released lock permits a new explicit local decision. It
does not certify how the earlier child exited. Retain its historical
state as unconfirmed.

Use a durable `starting` phase before launching the validator. Recheck
the ten second window, worker instance, barrier and emergency decision
under the write lock immediately before launch. A stop observed between
the two transactions prevents launch. Recovery treats a lost starting
or running check as unconfirmed even if a PID was never recorded.
A later stop must still identify that unresolved check. Reap before
recording exit and write the audit event and outcome atomically. A
temporarily busy writer cannot turn a finished check into a failed
supervisor or cause a second launch.

Check service and configuration approvals against a fresh clock after
obtaining the settings write lock and immediately before committing.
Preserve the approved broker public key digest in both one-use launch
authorizations and login registrations. Recheck it at activation and
against the signers loaded by the broker before a private home can be
bound or any requests served. A missing digest cannot authorize a
controller with private control or peers enabled.

For a service action with a recorded outcome other than confirmed,
return exit 4 with the request ID and saved decision. Distinguish a
pending action from an unconfirmed result. Replaying the ticket must
not repeat any native operation. Keep diagnostics free of local
credentials and launch arguments.
