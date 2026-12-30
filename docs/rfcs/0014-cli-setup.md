# RFC-0014 — Configure Hearth from a command line

**Discussion draft · 2026-12-28 · baseline [v0.1.0](https://github.com/sodeyama/hearth/tree/v0.1.0)**

This draft accompanies [RFC-0013](0013-multi-machine-control.md). It extends
[the terminal and agent design](0012-terminal-and-agents.md)
with a separate, narrowly authorized path for configuration. This describes a proposed interface. Use the command
reference built into the installed version to discover its capabilities.
The released v0.1.0 command list predates profile management.

## 1. Outcome

A person should be able to ask an assistant to prepare a console, a controller,
a worker or any combination, then verify what actually changed. Give it access
to the installed command reference and a constrained execution context. It
should need no web lookup, terminal emulator, manual TOML edit or graphical app.
A human can complete every protected step from a trusted CLI session.

Keep the existing two executables. Expose the entire configuration surface
through `hearth`. Document the lower-level `hearthd` entry points in the same
reference. Installing commands, configuring a role, enrolling a device,
installing models, starting a service, advertising capacity and accepting work
remain independently observable decisions. A fresh or restarted managed worker
accepts no work until the person responsible for that device starts sharing.

## 2. Discovery is an offline operation

| Invocation | Contract |
| --- | --- |
| `hearth -h`, `hearth --help`, `hearth help` | Print the entire reference, including setup, to stdout. Exit 0. |
| `hearth -h --json` or `hearth --json -h` | Print one versioned JSON object with the same coverage and a deterministic order. |
| `hearth setup plan -h`, `hearth help setup plan` | Print the focused reference, including applicable inherited arguments. |
| `hearth config schema --json` | Print the static, typed settings registry for this build, without reading a profile. |
| `hearth` in a terminal | Keep the live TUI and its context-sensitive starting page. No synthetic users unless the user passes `--demo`. |

Generate the text, JSON, validation rules and GUI bindings from the same
versioned command and settings definitions. Render the tree from metadata.
Never run a subcommand or load a configuration to discover its help.
For instance, `hearthd peer key` can create a key. The reference for it cannot.
Avoid dependence on a companion binary being present or in PATH. Embed the
matching daemon schema and report actual version mismatches only in diagnostics.
Route machine help before an eager text-help parser consumes `-h`.

Include the Guild database schema version in the full upgrade guide
and as the integer `data.capabilities.guild_schema_version` in the full
JSON reference. Derive both from the migrations built into this version.
This is the target of a successful broker open, including with private
control disabled. It makes no claim about an installed companion or a
particular database. Help must never open either to check. If the field
is missing, leave the target unknown. Never infer it from a release
string or the profile format. Back up the stopped Guild before opening
it with another build.

Print an index followed by complete sections. Include supported installation
and upgrade routes, required permissions, prerequisites, examples by role,
all paths and aliases, argument types, defaults, allowed ranges, conflicts,
environment variable **names**, exits, side effects, verification, recovery
and uninstall. Include a short example for an existing Guild. Mark platform
limitations explicitly. Allow focused queries so a small model can read one
section. No network, real environment values, current hostnames, personal
paths, keys, terminal controls, pager, prompts, writes or implicit demo.

## 3. One settings registry

For each writable entry record its stable key, scope, type, nullability,
default or required status, constraints and units, platform and release gates,
sensitivity, authority, allowed delegation bounds, source precedence, live
reload or restart semantics, setter, reset, import/export and verification
routes. Resolve each entry to a generic setting or a dedicated CLI transition.
Computed observations are read-only. A consent transition cannot be encoded
as a writable boolean. A screen-only setting is a release blocker.

The starting inventory covers 26 fields in
[GuildConfig, BrokerPolicy and PeerConfig](https://github.com/sodeyama/hearth/blob/v0.1.0/crates/hearth-daemon/src/config.rs),
8 in [WorkerConfig and RuntimeConfig](https://github.com/sodeyama/hearth/blob/v0.1.0/crates/hearth-daemon/src/worker.rs),
and 3 member CLI options for broker, identity and inbox. Treat each list of
scalars as one field and enumerate fields of nested records. The previews also
list proposed service, capacity, scheduling, audience and presentation settings.
Apply the same requirement when peers, new platforms or new UI controls arrive.

- `config list`, `config get KEY --effective` and `config schema` distinguish
  stored, defaulted and observed values, source, revision, age, uncertainty and
  restart requirements. Filter before serialization. Delegate only specific keys.
- `config set KEY=VALUE...`, `config unset KEY...`, `config import` and
  `config restore` generate a plan. They never commit by themselves. Use
  `config validate`, `config diff` and `config apply --plan FILE` for review
  and application. Support stdin for bounded structured input and explicit
  private file output. Reject duplicate keys, unknown or unsupported fields,
  conflicting sources, type errors and invalid combinations before changing state.
- Each scalar has one parse rule from its schema. Lists and records use JSON.
  Replace a typed collection atomically or specify a stable item ID. Preserve
  ordered runtime preferences. Array indices are unsafe identities across revisions.
- For existing member connection options retain flag, supported environment
  variable, named profile, then built-in default precedence. Never persist
  ambient overrides. Bind automated changes to an explicit profile, host and
  expected revision. Conflicting destination overrides invalidate the plan.
- `config export` produces a redacted snapshot. Never export private key bytes.
  Keep credential references local. Refuse incomplete conversions to a legacy
  format when they could remove restrictions. Separate an authorized backup
  from a diagnostic report or reusable template.

Import old TOML without modifying the original. Preserve source-relative paths
and require a base for relative paths on stdin. Verify the backup, show
incompatible defaults, validate against the actual loaders and stage a new
profile with intake off. Empty `worker.primitives` historically accepts every
primitive. Never convert it to consent. Require explicit audience and work types.
A changed Guild identity, key or data location needs a protected migration step.
Never copy a member secret to a worker or point two workers at one state root.

## 4. First use and subsequent changes

Start with the installed programs on each authorized host. Package manager
permissions remain local. A trusted local host owner establishes the profile or
uses `hearth access bootstrap` to issue a single-use, expiring grant bound to a
new profile name, host, isolated principal, allowed roles and safe defaults.
A remote agent cannot nominate a first administrator. A deployment tool may
run approved steps on each host. The Hearth controller never receives an
arbitrary shell command, script or untrusted path to run on a worker.

| Role | Setup result | Independent next decision |
| --- | --- | --- |
| `controller` | Verified host, data root, Guild policy, private listener and service plan | An operator approves service installation and exposure. No GPU needed. |
| `console` | Local client preferences and a verified home binding, or a clear unbound status | Use an invitation and wait for membership approval if needed. A console needs no model or local broker. |
| `worker` | Private supervisor configuration, local credential reference, limits and capabilities | Pair with the owner, verify the fingerprint, install an approved runtime and choose recipients before accepting work. |
| Combined | One host with isolated roles and independent service states | Closing the console leaves the other roles unchanged. |

The following is a proposed noninteractive session on a trusted console host.
The first command generates a private plan. Only an explicit apply changes the
profile. Stop on failure. Never run a suggested shell string from an error.

```sh
hearth -h --json
hearth setup plan --profile desk --role console --set console.refresh_secs=5 --out desk.plan --json
hearth config validate --profile desk --plan desk.plan --json
hearth config diff --profile desk --plan desk.plan --json
hearth setup apply --profile desk --plan desk.plan --json
hearth setup status --profile desk --json
hearth doctor --profile desk --json
```

Configure a worker with `--role worker`, or select
`--role controller,worker,console` on a single host. Setup explains all missing
inputs and leaves incomplete roles inactive. A usable local profile can still
be waiting for membership or a device confirmation. Expose that distinction.
Run `doctor --connect` only for a permitted, pinned target. Diagnose local
prerequisites by default. Print the next required decision as structured data.

The trusted owner may delegate a bounded value for an existing profile.
For example, run `hearth access grant --profile desk --principal helper --role console --allow console.refresh_secs --range 5..30 --ttl 15m --json` in the trusted owner session.
After the owner grants the isolated principal permission to set
`console.refresh_secs` between 5 and 30 seconds for profile `desk`, the
assistant can perform the following change without a human editing a file.

```sh
hearth config set --profile desk console.refresh_secs=10 --out change.plan --json
hearth config diff --profile desk --plan change.plan --json
hearth config apply --profile desk --plan change.plan --json
hearth config get --profile desk console.refresh_secs --effective --json
```

## 5. Authority and recovery

Keep the current job-only `hearth agent --json` and `hearth mcp` operations
unchanged. Any assistant may read public help. For configuration, a trusted
owner or operator grants a separate principal specific actions, profile,
device generation, fields, value bounds, duration and allowed effects. Use
`access grant`, `access list` and `access revoke` from a trusted CLI.
Verify each operation at the service or trusted local boundary even when
the client is modified. Enforce the same rules for CLI, TUI and SwiftUI.

Use a separate OS principal and a restricted local service providing only
typed operations. Pass references to a protected secret store or inherited
descriptors to trusted commands. Never give the assistant the owner's shell,
operator socket, credentials, terminal or arbitrary file access. An unrestricted
shell with those rights defeats tool restrictions. Without isolation, use only
public metadata, redacted templates and a human-run import. Remote agent
products do not receive a connection or installed integration by default.

A mixed plan with one disallowed change commits nothing. Recheck the effective
result of resets and imports. For eligible protected changes, an authorized
person independently inspects `config diff` and invokes `hearth approve
--profile NAME --plan FILE` from a separate trusted session. The decision
binds the exact canonical action, subject, target, base and digest with expiry.
A changed or reused plan cannot inherit it. Human-only actions use their own
commands. No `--yes` or environment variable grants authority.

Membership, device enrollment, grants, exposure, key rotation, sharing,
emergency unlock, credit, experiment submission and publication remain explicit
decisions of their respective principals. Starting a service cannot start
sharing. An emergency lock can only be cleared locally. Clearing it leaves
intake off. Preserve Home Guild audit rules, fixed runtimes and NCU accounting.

Each plan carries a format version, immutable target, generation, role,
revision, capability set, requested changes, effect summary, expiry and request
ID. A plan file grants nothing. Recompute effects, validate the target and
recheck authority immediately before commit. Stage and atomically switch
local configuration. Record the previous safe revision and deduplicate by
request ID and intent. Replaying the same accepted plan returns its recorded
outcome subject to current read access. Reusing an ID with different intent
fails. Rollback is a newly validated plan. Never restore a revoked grant,
expired enrollment, pending approval or sharing consent.

A service failure after persistence is observable as pending or failed.
Show stored and effective state separately. On uncertain delivery query
`operation status REQUEST_ID` before resending. Track outcomes per machine.
If one of two workers is offline, leave it unconfirmed and retry only that
target after revalidation. A multi-host change has no global transaction.
Keep a bounded audit trail of principal, target, fields, decision, revision,
request ID and outcome without secrets or unfiltered payloads.

## 6. Machine contract and acceptance

For new structured setup and configuration operations invoked with `--json`,
write one UTF-8 document to stdout even on
parse errors. Never read a terminal, launch a pager or print progress to
stdout. Only read explicit input streams. Preserve existing JSON and JSONL
contracts in [the terminal guide](../terminal.md).
Return one versioned result with `ok`, either `data` or `error`, and a
stable machine code. The following refusal exposes no private state.

```json
{
  "version": 1,
  "ok": false,
  "error": {
    "code": "approval_required",
    "field": "controller.listen",
    "retryable": false,
    "next_action": "request_operator_review"
  }
}
```

| Exit | Meaning | Automation |
| --- | --- | --- |
| 0 | Requested operation succeeded | Inspect readiness and effective state before declaring setup complete. |
| 2 | Invalid input | Correct the indicated fields. |
| 3 | Unavailable, unsupported or forbidden | Check capabilities or scope. Do not probe other targets. |
| 4 | Connection failed or outcome unknown | Query recorded outcome before retrying a write. |
| 5 | Invalid response | Stop and report the failure. |
| 6 | Revision, identity binding or capability conflict | Regenerate and re-review the plan. |
| 7 | Independent approval required | End without prompting. Await a trusted decision. |

Exits 6 and 7 are proposed only for new operations. Reject unknown major
versions. If an older build returns plain text for JSON discovery, report the
missing capability and stop. Never guess flags or edit TOML as a fallback.
Record independent structural and behavior checks during local testing.

1. Compare all parser paths and options, daemon definitions and writable
   controls with both reference formats. Fail for missing entries or stale
   help. Run with no home directory, dummy secrets, closed stdin and blocked
   networking. Assert identical help, no writes and no actual settings.
2. Exercise every setting through the approved CLI route. Test defaults,
   bounds, invalid combinations, resets, migration, round trips, protected
   fields, restart and observed state. Retain legacy invocation snapshots.
3. Give an isolated client only the full help and its allowed objective.
   Cover a single Mac, a separate controller with two workers, and a member
   joining an existing Guild. Verify setup, authorized application, diagnostic
   outcome and the absence of unintended work, downloads and publications.
4. Compare a valid grant with no grant, expiry and revocation. Test a
   rewritten target, a mixed plan, delayed acknowledgements, duplicate
   requests, invalid input, unsupported platforms and a partial outage.
   Verify zero unauthorized changes, duplicate effects and secret disclosures.
5. Before enabling service changes, review the new trust boundary independently.
   Keep real-machine results private. Check the existing release suite
   and reproduce a first-time installation using only published guidance.

## 7. Local implementation boundary

The first implementation binds each plan to one private local state directory.
Its installation ID identifies a state store, never a person's identity or a
trusted hardware identifier. Moving a live store between machines is unsupported.
Use a separate store and plan per host. The host keeps the proposed values
private. A plan presented for review carries a bounded, redacted description
and a one-use reference to the stored intent. Creating a plan can initialize
this private store. No profile, listener, service or grant is activated by a
preview. Keep the old configuration usable until a transaction commits.

The controller and worker formats remain the daemon's own configuration
formats. Explicitly selecting a console profile is the only way its connection
preferences can affect an existing member invocation. A worker configuration
alone does not express device consent. Do not translate a managed restriction
into an unrestricted legacy poll. Report unavailable features in the build
rather than treating an absent permission or observation as a successful action.

A configuration helper may go silent, send a duplicate, withhold an
acknowledgement, swap a reviewed plan or try to infer settings outside its
grant. Bound requests, validate peer identity at both ends, scope readbacks
as strictly as writes, expire pending changes and never grant a helper access
to the owner's files. An unauthenticated local client cannot act by naming a
principal. Test these rules without a production key or a live provider.

## 8. Local service transitions

The owner can plan a single transition on the same private installation.
Require a profile and one background role. A console has no installable
background job. In addition to the checks in §5, bind the approval to the
service action, the last service operation, the exact prior supervisor
instance and the current executable path and digest. The plan describes
the effects in full. Validate with `config validate`, inspect with
`config diff`, approve with `approve`, then execute with `service apply`.
Keep this path outside the helper socket. Fail closed if a plan from
another profile, build, host, role or action is supplied.

| Action | What an approved application can change |
| --- | --- |
| `install` | Register a role and executable for this installation. Leave it stopped. |
| `start` | Start the registered role now, independently from the caller's terminal. |
| `stop` | Request a graceful stop of the observed instance. |
| `restart` | Require that exact instance to acknowledge a clean stop before starting its replacement. |
| `enable` | Register startup on a later login. Require the role's autostart preference to be true. |
| `disable` | Withdraw the login entry. Leave the current instance alone. |
| `remove` | Drop the registration after shutdown and removal of the login entry. Retain all data. |

Manual foreground operation remains independent of installation. Keep the
instance-specific `service stop` usable for immediate local shutdown without
constructing a lifecycle plan. If stopping fails, never choose a process to
kill using a name, port or PID. A pending stop blocks an automated restart.

Save a durable per-role operation ID before an external effect. A duplicate
application returns the recorded outcome, including pending and failed
states. Recover an interrupted transition by inspecting `operation status`
and `service status` and making a new plan for the actual state. No automatic
retry of an uncertain launch. Reject a late child unless its one-time launch
matches the current transition, expected prior instance, private installation,
registered executable and approved profile revision. Do not report the role
as running until the child acknowledges its own instance. A controller must
also have acquired the data-directory lock and bound the listener.

An immediate start runs a fixed command in a separate process group with no
terminal streams or inherited credentials. The optional login entry uses a
user launch agent on macOS or a systemd user unit on Linux. It can start
only the registered profile and role. Require boot-time validation of the
registration, executable, explicit autostart preference and approved revision.
A changed profile invalidates automatic startup until reviewed again.
Refuse a root account, an unavailable manager, an unsafe user directory or
a conflicting file. Never run a shell, source the user's environment files,
overwrite a service or issue a blanket unload. Disable only Hearth's exact
entry. Distinguish a configured login entry from a running supervisor.
A user service depends on the user's login and the host being awake.

A silent supervisor can delay restart, a delayed child may outlive its
authorization and an unrelated service may occupy a chosen name. Test a
late launch after a later operation, mutated and expired plans, duplicate
effects, foreign login files, changed programs and interrupted shutdown.
Do not exercise login registration in a contributor's actual user account
in the test suite. Use temporary stores and isolated service directories.

## 9. Setup guidance for small clients

The full JSON reference and the focused `hearth help setup --json`
response both include `data.setup`. The object describes version 1 of
the non-interactive configuration workflow. Its paths name entries in
the full command index, including the first-use steps, independent review,
reconciliation and the final readiness check. Paths are identifiers. An
assistant builds argument arrays from its own allowlist and the option
schema. Never execute a help string, diagnostic, or returned path.

An agent keeps a journal per installation and profile containing only
non-secret references to the outstanding request and its outcome. It
stops for review when the plan requires approval. Neither a hint nor
access to a command grants permission. A receipt for applying settings
does not start a role, enroll a device or authorize sharing. The next
read of the saved revision can reveal a concurrent change.

The error map covers new configuration operations with JSON output.
Match the actual exit, envelope version, error code and next action.
Parse errors in older builds may have no envelope. Stop on an unknown
response or a missing capability. In particular, exit 4 can mean the
outcome of a service action is pending or unconfirmed. Resolve the
exact request and observe the affected service before considering any
further change. A read-only diagnosis can succeed while a role is
blocked. No agent should infer permission or readiness from exit 0.

## 10. First use of a controller directory

On Unix, create missing Guild state directories with owner-only access
whether the first local action opens a broker, registers a member or
creates the controller key. Use private creation modes from the start.
Leave existing directories and their permissions intact. A managed
controller must still decline an insecure existing location. Diagnose
it before proceeding. Never change someone else's permissions or
substitute a new data directory during recovery.
