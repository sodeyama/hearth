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

## Prepare one or more hosts

For one computer select all three roles. This only prepares the profile.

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
The existing job-only agent and MCP tools keep their own restricted access.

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
