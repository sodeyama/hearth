# Configure Hearth from a terminal

Use a build from this checkout on macOS or Linux. The v0.1.0 binaries
predate these commands. Check the executable you will run with
`hearth -h --json`. It must return version 1, an `ok` value of `true`,
and entries for `hearth setup plan` and `hearth config schema`. Stop if
the output is plain text or the required capability is missing.

| Role | Where to configure it | What needs separate permission |
| --- | --- | --- |
| Controller | The machine that keeps the Guild queue and ledger | Serving the Guild, advertising an endpoint and approving peers |
| Worker | Each computer that might eventually offer compute | Enrollment, runtimes, resource limits, recipients and sharing |
| Console | The computer used to submit and observe experiments | A member key and admission to the home Guild |

A name identifies one profile on one installation. A profile can contain
several roles. Two machines with profiles named `lab` have separate
installation IDs and histories. Run commands on each authorized machine.
A remote shell on the controller is never granted to a worker.

For server deployment, see [Hearth on Linux](headless.md).
The commands below use the installed binaries for the selected checkout.

## Read setup help from an agent

Start with `hearth -h --json` to check the installed command tree.
For a small context window, keep just the setup contract and look up
one command or setting at a time.

```sh
hearth help setup --json
hearth help setup plan --json
hearth config schema console.refresh_secs --json
```

The first response includes `data.setup`. Check both the envelope and
setup versions. Read `commands` as identifiers, and allow only the
operations needed for the task. `approval.automatic` is false. A request
for review ends the assistant's work until an authorized owner decides
on the trusted machine. Keep the request ID with the target installation
and the profile. Compare a failure's exit, `code` and `next_action` with
the advertised `errors`. Stop on any mismatch.

In the settings schema, `setter` identifies the field to assign.
`constraints` and `unit` apply to that value. A record inside a list
uses the list's setter. `storage_only` marks a saved preference. Check
`activation` and `gate` before assuming it is in effect.
`delegable` identifies eligible fields. Changing one as an assistant
also requires a live grant for the exact target and value range.

## Join an existing Guild

Start from [a registered identity](guild.md#join-as-a-member). Verify the
broker with its operator. The following commands create a private plan for a
console. Keep the key on the member's computer.

```sh
hearth setup plan --profile desk --role console \
  --set console.broker=https://broker.example \
  --set console.identity="$HOME/.hearth/member.key" \
  --set console.refresh_secs=5 --out desk.plan --json
hearth config validate --profile desk --plan desk.plan --json
hearth config diff --profile desk --plan desk.plan --local
hearth setup apply --profile desk --plan desk.plan --json
hearth setup status --profile desk --json
hearth doctor --profile desk --json
```

Review the private diff in a trusted terminal. If the plan requires
approval, [review it separately](#approve-a-change) before applying.
`setup status` shows saved roles. `doctor` checks local prerequisites.
The exit code signals whether the diagnosis ran. Inspect the checks for
missing inputs and blocked roles.

To send one signed membership request, supply the verified endpoint and
Guild. Only a literal loopback address may use HTTP in this probe. For
other addresses use HTTPS. No lease is requested.

```sh
hearth doctor --profile desk --connect \
  --expect-broker https://broker.example --expect-guild lab.example --json
hearth tui --profile desk
hearth status --profile desk --json
```

Connection flags take precedence over `HEARTH_BROKER`, `HEARTH_IDENTITY`
and `HEARTH_INBOX`. Those variables override explicitly selected console
preferences. A named console without an identity never implicitly picks up
`hearth.key` from your current directory. Invocations without `--profile`
keep their previous behavior. Setup and the diagnostic probe never persist
or follow ambient connection overrides.

## Check whether a worker can offer compute

To diagnose a worker without starting a job or contacting a reservation
service, choose its profile explicitly.

```sh
hearth doctor --profile worker --role worker --json
```

Check `data.capabilities.worker_diagnostics_version` in
`hearth -h --json`. With version 1, read `data.checks[0].managed_execution`
in the worker response. Treat missing evidence as unavailable. The
current build keeps `supported` false, even after control pairing. If
`next_action` asks for worker restrictions, review `missing` with the
owner. An agent must never try another reservation mode to clear a block.

| Configured mode | Meaning of `handoff` |
| --- | --- |
| `unconfigured` | No reservation mode has been selected. |
| `dedicated` | External handoff does not apply. Local exclusivity is still required. |
| `external` | No verified handoff. An external booking alone is insufficient. |

Check `exclusive_pool` and `wake_fence` separately. A null
`shutdown_bound_ms` means the host has no verified upper bound on
stopping the job. Repeated measurements cannot supply that guarantee.
See the [execution requirements](rfcs/0019-reservation-stop.md#23-diagnosing-a-managed-worker-before-sharing).

## Prepare one or more hosts

For one computer select all three roles. This only prepares the profile.
See the [single-host walkthrough](private-devices.md#one-computer-for-all-three-roles)
to include a member identity and connect the three roles.

```sh
hearth setup plan --profile solo --role controller,worker,console \
  --set controller.domain=lab.example --out solo.plan --json
```

For a dedicated controller and two workers, prepare each in its own shell.
The controller needs no GPU. The display does not need a local broker.

| Host | Command |
| --- | --- |
| Controller | `hearth setup plan --profile lab --role controller --set controller.domain=lab.example --out hub.plan --json` |
| First worker | `hearth setup plan --profile lab --role worker --set worker.label=north --out north.plan --json` |
| Second worker | `hearth setup plan --profile lab --role worker --set worker.label=south --out south.plan --json` |

Run validate, diff, setup apply and doctor for each plan in its own store.
Never distribute the member key to provide managed execution. Setup
does not install services or models, publish capacity, stop legacy workers
or start computation. `intake: off` describes the managed role. The absence
of a runtime observation tells you nothing about an independent process.

To pair machines, [enable private device control](private-devices.md).
Keep the member key on the console. A device uses a separately generated
credential. Configuration grants cannot enroll devices or change the
broker pin. For a [read-only screen](private-display.md), prepare
a dedicated console profile without a member key or inbox.
Follow the [controller upgrade steps](headless.md#upgrade-recover-or-remove)
before opening an existing controller. Start it with the intended partner
list once after upgrading, then stop it for offline membership decisions.

## Run a local service

A controller serves the saved Guild. Starting it can resume jobs, audits,
delivery and publication checks. Verify the listener, approved runtimes
and the data directory first. A new controller creates a new queue unless
it points at existing state. Stop older servers before upgrading. Use
private local storage that supports file locking. Keep backups of the
whole directory and its keys.

To run in a terminal without registration, choose one command per process.
The controller uses the existing broker. A worker supervisor tracks the
local process with **intake off**. This build cannot authorize a managed
device to accept work. A legacy `hearthd worker` has separate authority
and can start computing immediately.

```sh
hearth service run --profile lab --role controller
hearth service run --profile lab --role worker
```

Use another terminal for observations and a graceful shutdown. Copy the
current `instance` from status. A new process has a different ID. A stop
for an old instance fails. A console can exit at any time.

```sh
hearth service status --profile lab --role worker --json
hearth service stop --profile lab --role worker --instance INSTANCE --json
hearth service status --profile lab --role worker --json
```

A saved stop request is pending until the matching instance reports
`stopped`. A failed or stale report deserves investigation. A lost
heartbeat does not confirm shutdown. Use `doctor` for a role summary
and `config get controller.listen --profile lab --effective --local`
to compare a saved listener with the last observed controller revision.
Only inspect private values on a trusted terminal.

### Check services offline

Open the local dashboard without a member key or a network connection.
Add `--once` to print a single observation. In a connected console,
press **4** for the same profile's local services.

```sh
hearth tui --profile lab --services
```

Use **!** to review an emergency lock and worker shutdown. Press **Y**
to confirm that exact instance or **Esc** to cancel. The controller
keeps serving. A new
instance invalidates the earlier confirmation. Quitting with **q**
leaves both services alone.

### Stop the local worker slot

The local owner can act while disconnected, even before pairing.
Use the worker profile on the machine. No member identity is needed.
A console on another host uses [device control](private-devices.md).

```sh
hearth sharing status --profile lab --json
hearth sharing stop --profile lab --mode now --json
```

| Mode | What to verify |
| --- | --- |
| `intake` | The new barrier cancels queued checks. The current check may continue. |
| `finish` | New requests under the old barrier are blocked. If a check is running, look for `exit_confirmed`. |
| `now` | The emergency lock is saved. If a check is running, wait for the supervisor to interrupt it and confirm exit. |

When automating, persist a fresh 32-digit lowercase hex ID and pass it
using `--request-id`. Retry the same mode and ID. A repeat observes the
first decision. A new stop requires a fresh ID. The local barrier and
the controller's stop revision are independent counters.

```sh
hearth sharing status --profile lab --request-id REQUEST_ID --json
```

Check `stop.state`. With no active check, `intake_closed` records closure.
`pending_exit` and `exit_unconfirmed` do not prove a process has stopped.
If a supervisor disappeared, a later supervisor cannot certify that exit.
Treat a recorded PID as historical. Do not signal it.

An emergency lock persists across enrollment and restarts. A remote
decision cannot clear it. At the machine, check for outstanding work and
use the current `emergency_lock` from status to unlock. Intake stays off.

```sh
hearth sharing unlock --profile lab --lock LOCK_ID --json
```

To exercise the local controls, run a worker supervisor. Read its
`instance`, `revision` and `barrier` from `sharing status` and pick a new
request ID. This starts **one bounded validator** for a built-in dry-run
manifest. The check lasts several seconds. During that time try a stop
from a second terminal. Afterwards inspect `check.phase` and `check.reaped`.

```sh
hearth sharing check --profile lab --instance INSTANCE \
  --if-revision REVISION --barrier BARRIER --request-id REQUEST_ID --json
hearth sharing status --profile lab --request-id REQUEST_ID --json
```

This is a [process check](rfcs/0017-local-stop.md). It cannot accept an
external task or execute a model. It provides no evidence of GPU runtime
termination, audit or settlement. Independent workers are unaffected.

### Run without keeping a terminal open

Use the installed executable at a stable private path on the intended
host. The local owner plans, reviews, approves and applies **one**
transition at a time. An assistant with a configuration grant cannot
control a process. For example, register the controller first.

```sh
hearth service plan --profile lab --role controller --action install --out register.plan
hearth config diff --profile lab --plan register.plan
hearth approve --profile lab --plan register.plan
hearth service apply --profile lab --plan register.plan
hearth service status --profile lab --role controller --json
```

Next, repeat the sequence with `--action start` and a **new** filename.
Check `running`, `observed_revision` and the instance. An immediate start
runs the fixed executable in a separate process group with the terminal
streams closed. It has no automatic restart policy. Treat a pending or
unconfirmed outcome as unresolved. Read `operation status` for the saved
request and check the actual instance before making a fresh plan.
An unresolved `service apply --json` with a saved decision returns exit
4 with `error.request_id` and `error.status` (`pending` or `unconfirmed`).
Replaying the same plan returns that decision. It cannot start or stop
the service a second time.

| Action | Effect |
| --- | --- |
| `install` | Register this executable for this profile and role. |
| `start` | Start one registered role now. Worker intake stays off. |
| `stop` | Request a clean shutdown and wait for confirmation. |
| `restart` | Wait for the approved instance to stop, then launch once. |
| `enable` | Write a user login entry for this profile revision. |
| `disable` | Disarm the login entry and withdraw the matching file. |
| `remove` | Forget the stopped, disabled registration. Keep keys, profiles and queues. |

Login startup requires a separate preference (`controller.autostart` or
`worker.autostart`), an approved `enable` plan and an available user
service manager. Review the actual files and paths first. Hearth uses a
[launch agent](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html)
in the user's `Library/LaunchAgents` on macOS or a
[systemd user unit](https://www.freedesktop.org/software/systemd/man/latest/systemd.unit.html)
in `$HOME/.config/systemd/user` on Linux with the standard configuration
directory. A registered entry takes effect on a future login. It depends
on the login session, host availability and local OS policies. A file on
disk alone does not confirm a running service.

To try this without changing your login settings, build the commands
with `cargo build --locked --bins` and run `python3 -B scripts/login.py`
in the checkout with a live user service manager. The test creates a
temporary home, checks the generated launch arguments and runs them
directly. It verifies closed intake, stops the exact worker and checks
that the revoked entry cannot restart it. Confirm startup at a real
login separately if you choose to enable it.

After a profile revision change, disable and re-enable the entry with fresh
approval. Before replacing an installed binary, disable startup, stop the
service, remove its registration and back up the profile and data. Then
register the new build. Changed login entries or entries from another
installation are never overwritten. If a transition fails, inspect the
entry and the two status reports before attempting recovery.

## Approve a change

Inspect valid keys, preview a change and check its effect. For a list of
records use its parent key to replace the entire JSON array. Order matters
for runtime choices. The schema also identifies preferences currently
stored without enforcement.

```sh
hearth config schema --role worker --json
hearth config list --profile desk --effective
hearth config set --profile desk console.refresh_secs=10 --out change.plan --json
hearth config diff --profile desk --plan change.plan --json
```

When `approval_required` is true, pause. An authorized person should run
`hearth config diff --profile desk --plan change.plan --local` on the
trusted host and review the complete values. To approve the exact change,
run `hearth approve --profile desk --plan change.plan`. Approval by itself
changes no preferences. Applying it still requires a valid, current plan.

```sh
hearth config apply --profile desk --plan change.plan --json
hearth config get --profile desk console.refresh_secs --effective --json
```

`--effective` resolves profile defaults and local paths. `observed: null`
means the runtime has provided no observation. `config unset` previews
reverting a key to its default. `config restore --revision N` previews a
new revision with earlier settings. Neither can restore a grant or consent.
Changing a path does not move a database or replace a key. Back up these
resources before planning a move.

## Import and export

Keep the original file as a backup. Imports leave it intact. Paths in TOML
are relative to the source file. With `--input -` use `--base-dir DIR` for
relative paths. Supply an absolute directory. Inputs are limited to 256 KiB
and a profile to 64 KiB.

```sh
hearth config import --profile lab --format guild-toml \
  --input guild.toml --out import.plan --json
hearth config diff --profile lab --plan import.plan --local
```

Use `config apply` after any required approval. A normal export hides
private references. A redacted snapshot with omitted settings cannot be
reimported as a full backup. Use an explicit new file for a private backup.

```sh
hearth config export --profile lab --json
hearth config export --profile lab --local --out lab.backup --json
hearth config export --profile lab --local --format guild-toml --out lab.toml
```

Protect the backup, which contains local references. Key bytes stay in
their original files. For legacy `worker-toml`, specify the accepted
primitives explicitly. An empty list means all work in the old worker
and blocks managed intake. Export rejects explicit restrictions that
the old worker cannot represent. Running `hearthd worker` can immediately
accept work independently of managed settings.

## Delegate one setting

Use a separate, unprivileged OS account for an assistant. All processes of
that UID share its authority. The account must have no access to owner
files, credentials, private terminals or the owner's shell. Without that
separation, give the assistant only public help and redacted templates.
The existing agent and MCP tools keep their own restricted access.

In a trusted shell issue one grant and run a foreground listener. Replace
the example UID, grant ID and socket path. Use an owner-controlled directory
searchable by the helper. Other users must have no write access to it.
Keep the private profile store elsewhere.

```sh
hearth access grant --profile desk --principal 502 --role console \
  --allow console.refresh_secs --range 5..30 --ttl 15m --json
hearth access serve --profile desk --grant GRANT_ID --socket /absolute/path/setup.sock
```

The helper confirms the owner's numeric UID. Both sides authenticate their
peer through the local socket. The ID selects the grant and cannot
substitute for UID authentication. Under the helper account in Bash or zsh,
use the same route on every call.

```sh
route=(--profile desk --via /absolute/path/setup.sock --owner-uid 501 --grant GRANT_ID --json)
hearth config set "${route[@]}" console.refresh_secs=10 --out helper.plan
hearth config diff "${route[@]}" --plan helper.plan
hearth config apply "${route[@]}" --plan helper.plan
hearth config get "${route[@]}" console.refresh_secs --effective
```

A grant permits one bounded interval for one setting. A reset must fall
within it. A mixed change fails in full. For a fresh installation the
owner may instead issue `hearth access bootstrap --profile desk
--principal 502 --role console --ttl 15m --json`. This permits one setup
with exactly the selected roles and safe defaults. Set no values or other
roles in that request. The service checks expiry and revocation at every
operation, including repeats and reads.

From another trusted shell, use `hearth access list --profile desk`,
`hearth access audit --profile desk` and `hearth access revoke --profile
desk GRANT_ID`. Closing the listener alone leaves the grant on record.
Revoke unused grants. The audit shows up to 100 recent events per profile
from a rolling log of 1,000 events across the installation.

## Recovery

The private store is `HEARTH_HOME/profiles-v1` or `$HOME/.hearth/profiles-v1`.
Keep it on local storage. Back up private files and keep installations
separate. A plan expires after 15 minutes. Its redacted file identifies
the exact private intent on the original host. Pass `--if-revision N` when
planning to detect an intervening edit.

| Exit | What to do |
| --- | --- |
| 0 | Inspect the returned state and next action. |
| 2 | Check arguments and the installed schema. |
| 3 | Verify role, profile name, permission and operating system support. |
| 4 | Check `hearth operation status REQUEST_ID --profile desk --json` for an uncertain write. |
| 5 | Stop and investigate an unexpected response. |
| 6 | Generate and review a fresh plan. |
| 7 | Request an independent decision on the trusted host. |

After a lost acknowledgement, replay the identical accepted plan only
with current authorization. It returns the recorded result. If one host
is unreachable, keep the receipts from the other hosts and resume only
the unconfirmed operation. No cross-host transaction is implied.
