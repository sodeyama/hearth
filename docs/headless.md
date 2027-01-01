# Run Hearth on Linux without a desktop

This guide uses the source checkout with profile management. The published
v0.1.0 commands predate it. Keep the same checkout on each host. Choose a
separate private profile store per OS account. A controller and a worker
may share a computer. Neither requires a graphical desktop.

| Install where | Choose | What to verify |
| --- | --- | --- |
| The always-available Guild host | `controller` | One writer for a backed-up data directory. No model, Docker or GPU is needed. |
| Each compute host | `worker` | The supervisor starts with intake off and stops independently. No model is launched. |
| The operator's terminal | `console` | The member's key stays here. Closing the console leaves independently launched roles running. |

## Install matching commands

Use a normal user account with a private home. The installation and all
parents of its executable must be trusted. Avoid group-writable build
directories. Install the [build prerequisites](installation.md#build-from-source)
and your system's CA certificates. Choose a **new** prefix for this version.

```sh
umask 077
prefix="$HOME/.local/hearth/next"
cargo install --locked --jobs 3 --root "$prefix" --path crates/hearth-cli
cargo install --locked --jobs 3 --root "$prefix" --path crates/hearth-daemon
export PATH="$prefix/bin:$PATH"
command -v hearth
command -v hearthd
hearth --version
hearthd --version
hearth -h --json
```

Check that both paths are under the intended prefix. Keep that directory
on your PATH in future sessions. Require both the expected version and the
features in the JSON reference. Matching version strings alone do not
prove two checkouts expose the same commands. Require `hearth setup plan`,
`hearth service plan` and the commands you intend to use. Registration
records the selected executable. Leave its location and bytes unchanged.

For a rehearsal from the repository, run
`python3 -B scripts/installed.py --debug` as an ordinary user with Python 3.
This builds both commands in a temporary prefix under the target directory,
starts disposable loopback services and checks their removal and recovery.
It does not activate a login entry or require a GPU.

## Prepare a host

On the controller, choose your domain before applying the plan. The
following example creates a private Guild with a loopback listener.

```sh
hearth setup plan --profile lab --role controller \
  --set controller.domain=lab.example --out host.plan --json
```

On each worker, use a different private installation. Configure the
verified home broker when you have one. A local process check can run
without a broker.

```sh
hearth setup plan --profile lab --role worker --out host.plan --json
```

Use the following commands on the same machine as the plan.

```sh
hearth config validate --profile lab --plan host.plan --json
hearth config diff --profile lab --plan host.plan --local
hearth setup apply --profile lab --plan host.plan --json
hearth doctor --profile lab --json
```

If approval is required, stop and [review the change](setup.md#approve-a-change).
Check missing settings and blocked operations. To bind a console and
two workers, follow [private enrollment](private-devices.md). Use a trusted
encrypted route between hosts. A control report can confirm closed intake.
It cannot start a model or attest to completion of work.

## Start and check each role

Choose the saved role for this installation. Use a second shell to observe
a foreground service.

```sh
role=worker
hearth service run --profile lab --role "$role"
```

```sh
role=worker
hearth service status --profile lab --role "$role" --json
hearth tui --profile lab --services --once
```

For a controller use `role=controller` in each shell. Compare the current
and observed revisions. On a worker expect `intake` to remain `off`.
Record the instance ID before a [graceful stop](setup.md#run-a-local-service).
The worker's [emergency lock](setup.md#stop-the-local-worker-slot) also
works without a reachable controller.

For a background service, use the [reviewed registration and start
sequence](setup.md#run-without-keeping-a-terminal-open). Authorize each
role separately. Immediate start and startup at login are separate effects.
Before enabling login startup, check `/usr/bin/systemctl --user is-active
default.target` as the intended user. Hearth requires an active user
manager, its standard runtime directory and the default user configuration
path. Set the role's `autostart` preference, review a fresh `service plan`
with `--action enable`, and confirm the instance after the next login.
Do not change the machine's login policy on behalf of the user.
Without a user manager, use a foreground process or a reviewed immediate
start. Do not claim automatic recovery after logout or reboot.

## Upgrade, recover or remove

Read `data.capabilities.guild_schema_version` in `hearth -h --json`
from the **new** build. It reports the schema that its matching broker
will write. Help leaves existing databases untouched. If the field is
absent, the target is unknown. The release string and profile format
cannot establish compatibility.

1. Inspect pending stops, local checks and Guild obligations. Preserve
   pending uploads and configuration. Disable login startup for each
   enabled role with a reviewed `disable` action. Stop the exact instance,
   verify termination and `remove` its service registration.
2. Back up the full stopped data directory, private profile store, keys
   and pending work. Preserve ownership and permissions. Opening a Guild
   applies all pending migrations even with private control disabled.
   A broker limited to an earlier schema cannot reopen the upgraded file.
   Schema 28 saves membership decisions. Schema 29 reserves introductions.
   Schema 30 records the partner list used by the serving controller.
   Schema 31 separates control pairings, execution bindings, pinned
   physical pools and local consent. It leaves all managed intake off.
   Schema 32 isolates owner plans and attempts, including decisions
   retained for retries. It grants no new authority to run a worker.
   Schema 33 adds private results, writer receipts and audit samples.
   Leave space for result bytes in the database and its backup.
   Private results start pending review and do not create a credit balance.
   Schema 34 adds signed execution observations. A previous assignment
   with no such evidence still has an unknown start.
   Schema 35 stores the latest audience consent, pending challenges
   and per-viewer poll counts. Upgrading does not list a device.
   After restart, discard any displayed capacity until fresh consent
   and observations are available.
   Schemas 36–39 retain private job scopes, bids, decisions, commitments
   and audit evidence. Schemas 40–42 keep the rehearsal journal, download
   receipts and publication checks separate from live credit. Schema 43
   preserves stop targets and execution proofs. Schema 44 records waiting
   replies for retries. A missing proof still leaves a stop unconfirmed.
   Schema 45 records signed admission decisions for the isolated queue.
   The new table starts empty. Existing jobs have no admission receipt.
   Schema 46 adds isolated dispatch decisions. Keep the matching host
   book and controller backup together. Never reconstruct permission
   from an old poll or restore a live pool over an unresolved grant.
   Schema 47 adds the active retry ceiling. Upgrades leave it unset.
   Review the failure policy before starting a controller with device
   control. Startup closes previously returned shards that have reached
   the configured limit. A later increase cannot reopen them.
   Schema 48 adds one audit window per private receipt. Stop every
   older writer before migration. A connection left open cannot add a
   receipt without a matching window. Earlier receipts use 24 hours
   from their original acceptance. An old receipt can already be
   unverified at upgrade. Keep the matching pre-upgrade backup to
   return to an older broker.
   Schema 49 stores a controller signature for each new audit draw.
   It takes an unsigned copy of each bounded draw already present.
   A copy can detect changes after upgrade. It cannot establish which
   positions were drawn before migration. A connection still using
   schema 48 cannot add an unsigned window. Stop it before upgrading.
   Missing evidence, malformed positions or a changed selection
   prevent receipt recovery and job inspection. Replay also checks
   that the sample could have come from the original output.
   Retain the stopped backup and matching broker for investigation.
   These migrations grant no permission to accept work.
3. Install into a fresh prefix. Check both command paths before starting
   the same profile. Run `doctor` and compare the expected data path and
   domain on a trusted terminal. Review installation and startup again.
   Check the same jobs, retained emergency locks and pending stop IDs.
   After an upgrade or partner change, start the intended controller
   once and stop it cleanly before deciding any signed application or
   invitation offline. Starting a controller can resume pending work.
   A timeout calls for checking the original request, never a blind start.
4. Remove the old commands only after verifying recovery. Select the old
   prefix explicitly with `cargo uninstall --root "$old_prefix" hearth-cli
   hearth-daemon`. Leave the private store and backups intact. Never
   restore a stale copy as a second writer. Do not lose new receipts or
   undo revocations by reverting state.

## Keep GPU checks separate

A Linux architecture match says nothing about the GPU driver, an approved
image or an available device. `doctor` reports platform eligibility and
keeps GPU verification false. The installed smoke run uses the fixed
dry-run runtime. A legacy NVIDIA worker requires [separate preparation](guild.md#offer-compute)
and can accept work immediately. Do not start one as a diagnostic. On a
shared host require an exclusive reservation and verified expiry handling
before offering compute. Managed intake remains unavailable in this build.
