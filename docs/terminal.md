# Hearth in a terminal

[Install the member client](installation.md) and run `hearth` in an
interactive terminal. This opens the same live view as `hearth tui`.
With no identity, it shows setup. Only `--demo` loads sample data.
Use `hearth --help` for the command list and `hearth tui --once` for
a plain-text snapshot.

## Try it without a key

```sh
hearth tui --demo idle
```

On **Network**, press **Space** on Jo to select one writer. To try
automatic assignment within a list instead, start with **M**, select Jo,
move down twice and select Kai. **Enter** creates the example proposal.
Read it, press **Enter** to review the decision and **Y** to simulate
submission. **N** advances a report and **P** toggles playback. Follow the
verified count, the audit count and each writer's current shard. **H**
takes you to the publication obligation once the example job closes.

On a job, press **V** and choose an example reader with **j** or **k**.
**Enter**, then **Y**, simulates sharing. Press **N** to see the same
counts advance in the reader's status line. **X** revokes the grant.
This never starts an AI program or stores a configuration.

Try `--demo first`, `idle`, `active`, `several`, `draft`, `publication`,
`worker`, `offline` or `stop`. **A** introduces a proposal without moving
focus. **4**, **S**, **Y** simulate offering one slot. **!** closes intake
from any page and **N** simulates the worker exiting.

**Demo only.** These scenarios never open a key, contact a broker,
start a worker or save state. Names, capacity, assignments and costs
are examples. A live broker supports a private list of your
own devices. Public discovery and named writers remain in the demo. The terminal never controls an existing
`hearthd worker`.

## Inspect work on your own devices

On a source build, use the [private workflow](managed-assignments.md)
to inspect an existing job or an owner proposal. Press **d** in
[the private job view](managed-assignments.md#follow-one-experiment)
to see which device received each shard. An assignment or past start
does not prove current GPU use. The private queue is isolated and
intake stays off. To share progress with a tool, export
[aggregate counts](managed-assignments.md#separate-received-shards-from-verified-results).

## Read one job on another machine

[Authorize a separate display](private-display.md) for a short period.
Run `hearth tui --profile wall --display ID` on that machine. It shows
only the alias and the approved progress fields. **q** exits. No member
key, inventory or stop controls are available in this view.

## Follow your own jobs

Use an existing [Guild membership](../README.md#run-a-guild). Choose a
trusted broker on loopback or a private connection. Keep your key and
owner terminal beyond the reach of any agent.

```sh
export HEARTH_IDENTITY="$HOME/.hearth/member.key"
export HEARTH_BROKER="http://127.0.0.1:7717"
hearth
hearth tui --job "$JOB"
hearth tui --once
```

The dashboard chooses a starting page once. It checks membership and
connectivity, then prioritizes a publication report due, a pending
decision, experiments in progress and finally the network. A single match
opens its detail. Several open a list. A missing explicit target stays
unavailable. New observations update the page without selecting a different
experiment. Stale counts have an age. Reconnection never resubmits work.

Press **1** to see your connection to your home Guild and the totals
for your experiments. Move to a job and press **Enter** to inspect its
progress. The map shows only what the broker reports for your account.
Press **4** for this profile's services. A named console with a pinned
broker key also shows [the owner's enrolled devices](private-devices.md).
Open that view with `hearth tui --profile desk --devices`. Select one
with `--device ID --generation N` in place of `--devices`. Check the
selected owner and generation before sending a request. A question mark
in the free-slot column means the report is unconfirmed. Zero indicates
a recent report with intake closed.

| Keys | Operation |
| --- | --- |
| 1, 2, 3, 4, 5 or Tab | Network, experiments, review, this Mac, results and ledger |
| Up / Down or k / j | Move the selection or scroll the terms of a proposal |
| Enter / Esc | Inspect or go back |
| H | Choose a page again from the latest observation |
| V / X | On macOS and Linux, review live sharing for one job or revoke the current grant |
| 4 then S / A | Review intake closure on one / all enrolled devices. Confirm with Y or cancel with Esc. |
| 4 then ! | Review the emergency lock and shutdown of the local worker supervisor. Use `--services` to work offline. |
| ? / q / Ctrl+C | Show help or close the dashboard. The job continues. |

Use at least 80 × 24 cells, or 120 × 36 for a list with a preview.
Set `NO_COLOR=1` to disable color. `--once` prints plain text without
entering terminal mode. After an uncatchable termination run `stty sane`
and `reset` in the affected terminal if needed.

The member can also use machine-readable output directly.

```sh
hearth validate "$MANIFEST" --json
hearth balance --json
hearth status --json
hearth status "$JOB" --json
hearth watch "$JOB" --jsonl --interval 3
```

Each object contains `version: 1` and `ok`. Exit codes are 0 on success,
2 for invalid input, 3 for unavailable access or target, 4 for connection
failure and 5 for an invalid response. The old commands keep their human
output without these flags.

The watch sends `snapshot`, `heartbeat` and `stale` events. Each snapshot
replaces the previous one. Consume `seq` in increasing order within one
`stream`. After a disconnect accept a new stream only with a full snapshot.
The watch polls one request at a time with backoff up to 60 seconds. It
ends after closure and resolution of escrow. Add `--once` for one request.

Audited and doubtful counts are subsets of verified shards. Abandoned
attempts do not add shards. A closed job may still be awaiting assembly.
A digest means that the artifact is ready. The publication report,
publication check and member payment are separate events. See the
[member CLI](../README.md#run-a-guild) for download and publication.

## Inspect an invitation

From source, run `hearth tui --invitation FILE --guild DOMAIN
--broker-key LOCAL_KEY --peer-key REMOTE_KEY` using independently checked
public keys. Press **d** to expand both keys and origins. This is an
offline view of a saved document. Use [the operator workflow](introductions.md)
to check the current decision, approve or withdraw. A saved approval
cannot grant a worker permission to run.

Use `--once` to print the full text including the public keys. Add
`--json` for a verified snapshot with fingerprints instead of keys.
For automated input, [pass both public keys over standard input](introductions.md#inspect-end-and-recover)
with `--pins-stdin`. The machine output is specific to this offline view.

## Give a tool a limited view

Sharing is off by default. Neither `hearth agent --json` nor `hearth mcp`
opens the member connection. They expose only `hearth_capabilities` until
you supply an explicit source. Never give a tool a member key, the private
inbox, access to your terminal or an unrestricted shell on your account.
A restricted interface does not confine a program with other access.

### Share one stop observation

With a source build, choose one request from your private device
history. Run this in the owner's environment. Use a new path each time.

```sh
hearth managed handoff-stop "$REQUEST" --profile desk --out stop.json --json
```

This reads a fresh aggregate from your pinned controller. It never
issues a stop. Inspect the file. Only give a copy to the intended
reader. The copy has no job, request or machine identifiers. Counts
and timing are still private. In the reader's isolated environment,
set `COPY` to the file and use either standard input or MCP.

```sh
printf '%s\n' '{"op":"hearth_get_stop"}' | hearth agent --summary "$COPY" --json
hearth mcp --summary "$COPY"
```

The only tools are `hearth_capabilities` and `hearth_get_stop`. Neither
takes arguments. Both show when the observation was made and when
it expires. The supplied readers refuse it after 60 seconds. This
does not erase a copy or refresh the observation. Give the reader a
new export to update it. MCP requires a new session.

If two machines closed intake and only one returned the reservation,
check `execution_confirmed`, `idle` and `exit_unconfirmed` separately.
An idle machine needs no handback. One unknown exit must remain
unknown. Never use a copied report or a tool's response to free a GPU.

### Take a snapshot

As the member, choose a new output path and a job you own.

```sh
hearth handoff --job "$JOB" --out "$NEW_FILE"
```

Inspect the file. Only give a copy to the intended reader in an isolated
environment. On Unix the original file is created with mode 0600. It
contains a random job reference, counts, status, next action, observation
time and expiry. No member handle, real job ID, prompt, model, output,
balance, broker URL or destination is included. Even counts and timing
can be sensitive. A copy cannot be recalled. The supplied clients refuse
to read expired summaries after 15 minutes. Deleting an accessible source
ends future lookups from it. It cannot erase knowledge.

In the reader environment, set `COPY` to the absolute path of the copy.
Use one line on standard input per `agent` invocation.

```sh
printf '%s\n' '{"op":"hearth_capabilities"}' | hearth agent --json --summary "$COPY"
printf '%s\n' '{"op":"hearth_list_jobs"}' | hearth agent --json --summary "$COPY"
```

### Make a proposal and review it

1. The member chooses a validated, fixed manifest for work inside their
   home Guild. It must use the member's handle and Guild, leave `peers`
   false and use a supported primitive. Give each offer a new filename.
   Keep the inbox private. Its parent must already exist.
2. Export the offer with the following commands. The CLI saves the
   signed private proposal locally. The offer omits the signed bytes
   and cannot submit a job. A member can review their own request
   without involving a tool.

```sh
export HEARTH_INBOX="$HOME/.hearth/proposals"
hearth handoff --template "$MANIFEST" --inbox "$HEARTH_INBOX" --out "$NEW_FILE"
```

3. A reader of a copy can call `hearth_capabilities`, then `hearth_prepare`
   with the returned `template`. The same template always returns the
   same `draft_id` for this offer. `hearth_get_draft` accepts that ID.
   A detached offer only describes the pending state when exported.
   The tool cannot change any parameters. Return only the draft ID to
   the member, never a shell command supplied by a tool.
4. The member runs `hearth tui --review "$DRAFT"` with the ID printed by
   the CLI or returned by the reader. Check the exact audience, pinned
   inputs, parameters, estimate, audit, license, destination, deadline
   and manifest digest. Extra verification can increase the cost.
   The actual escrow is unknown until acceptance. The estimate is
   not a spending cap.
5. Scroll to the end with **j**. Press **Enter**, type the last six
   characters of the displayed job ID, then press **Enter**. To refuse,
   press **R**, then **Y**. **Esc** backs out of the confirmation.
   Bracketed pastes are ignored. The terminal cannot authenticate
   keystrokes against software controlling the terminal.
6. The client checks the sealed copy, member key, broker and 15-minute
   expiry again. A changed template requires another export. The decision
   is recorded by exclusive creation before sending. Do not edit, sync
   or remove the inbox or its decision files. If the reply was lost,
   reopen `hearth tui --review "$DRAFT"`. It checks the same job ID.
   If the job remains missing, consult the operator. The client never
   submits again automatically.

To tell the original reader what happened, create a new file with
`hearth handoff --review "$DRAFT" --out "$FOLLOWUP"` in the member
environment. This links the decision to the exported draft reference.
An unresolved intent returns `uncertain` with `submitted: null`.
A confirmed submission includes a new opaque job reference. A rejected
or expired offer has none. A pending proposal has no decision to export.
Send only the new file to the intended recipient. Open it in a new
reader session and use `hearth_get_draft` with the original draft ID.

### Grant a live read on macOS or Linux

Use only a trusted, separate, non-root OS account that cannot access
the member's shell, terminal or key. The permission covers **every
process on the chosen account**. Each side verifies the other account
through the kernel. A process name or the name of an AI product provides
no isolation. Use a detached copy if you cannot isolate the two accounts.

The owner creates a new local directory and chooses the eligible reader accounts.

```sh
DIR=$(mktemp -d /tmp/hearth-view.XXXXXXXX) &&
  chmod 711 "$DIR" &&
  printf '%s\n' "$DIR/progress" &&
  id -u &&
  hearth tui --agent-socket "$DIR/progress" --reader-uid "$READER_UID"
```

Keep the socket directory empty and controlled by the member. Group or
world writable parent directories are rejected, except a sticky root-owned
ancestor such as `/tmp`. Do not put a key or inbox in this directory.
Repeat `--reader-uid` to choose among accounts, for example
`--reader-uid 502=Study --reader-uid 503=Lab`. Labels are local hints.
Select a job, press **V**, choose one account with **j** or **k** and
check both the job and the numeric UID. Press **Y** to
grant access. Until then there is no socket. Only the approved account
can receive a response. Give that account the exact absolute socket path
and the numeric owner UID printed by `id -u`.

```sh
hearth mcp --socket "$SOCKET" --owner-uid "$OWNER_UID"
```

For one request, use `hearth agent --json` with the same two options.
The socket carries only a current view of the selected job. The reader
sends no application data. Press **X** to revoke. A lost connection,
lost membership, observation older than ten seconds, expiry or closing
the dashboard ends the grant. A new grant needs a new reader session.
If a crash left a socket on disk, start in a new directory.

### Read one observation without choosing a tool

Use an isolated reader with a private copy of a single export. Check
that `hearth -h --json` reports `data.capabilities.agent_brief_version`
as 1. These commands require a source build.

```sh
hearth agent --brief --summary "$COPY"
hearth agent --brief --summary "$COPY" --json
hearth mcp --brief --summary "$COPY"
```

The first command prints a short report with observation and expiry
times. Display it directly. Use the second command for typed values.
Neither command waits for a request on standard input. The third
starts a stdio server. With a valid source it exposes just one tool,
`hearth_brief`, with empty arguments. The tool returns both forms.
If the server sees a missing, changed or expired snapshot, access
ends for the session. Start a new session after choosing a new export.

| Selected source | Brief read |
| --- | --- |
| Job summary or live grant | Shared progress, verification and audit counts. Only a live grant can update. |
| Fixed offer | Pending proposal and estimated cost. The owner still has to decide. |
| Decision export | The owner's decision. A null `submitted` is uncertain. Never retry on that basis. |
| Stop export | Historical counts. Closed intake alone cannot prove that computation ended. |

For a host that tracks updates itself, omit `--brief`. Start with
`hearth_capabilities`. If a job is shared, call `hearth_list_jobs`
without arguments. Read one job with the returned `job_id`. Only call
`hearth_changes` when you have both the ID and a previous cursor from
that grant. Discard both when the grant changes.

### Connect an MCP host

Configure only the isolated reader. Prefer an absolute binary path in
an environment without inherited secrets. These are configuration
examples. Test the host with a synthetic summary first.

| Host | Example |
| --- | --- |
| [Claude Code](https://code.claude.com/docs/en/mcp) | Use a local stdio server with the command and arguments below. |
| [Codex CLI](https://developers.openai.com/codex/mcp/) | Use the TOML entry below in the reader's configuration. |
| [Cursor](https://cursor.com/docs/context/mcp) | Use the JSON entry below in a private MCP configuration. |
| [Devin Local](https://docs.devin.ai/desktop/devin-local/customizations) | Add the same command as a local stdio server. |
| Local model | Its host can run the stdio server or allow only the fixed JSON operations. |
| Remote host | Manually transfer only an inspected snapshot or offer if appropriate. Never expose this local socket on a network. |

```json
{
  "mcpServers": {
    "hearth": {
      "command": "/opt/hearth/bin/hearth",
      "args": ["mcp", "--summary", "/reader/progress.json"]
    }
  }
}
```

```toml
[mcp_servers.hearth]
command = "/opt/hearth/bin/hearth"
args = ["mcp", "--summary", "/reader/progress.json"]
```

For a live grant replace the argument list with
`["mcp", "--socket", "/absolute/path/to/progress", "--owner-uid", "501"]`,
substituting the actual path and verified owner UID. Restart the host's
Hearth session after selecting a new source.

The shared operation names are the MCP tool name or the JSON `op`.

| Regular operation | Arguments | Meaning |
| --- | --- | --- |
| `hearth_capabilities` | None | Current scope and permitted operations |
| `hearth_list_jobs` | None | The one shared job and a cursor |
| `hearth_get_job` | `job_id` | Counts and next action for this opaque reference |
| `hearth_changes` | `job_id`, `cursor` | Compare with the current observation, without waiting |
| `hearth_prepare` | `template` | Get the pending ID for this exact offer |
| `hearth_get_draft` | `draft_id` | Read the state at the time of export |
| `hearth_get_stop` | None | Counts from one historical stop export |

A snapshot is fixed. Only a live grant changes over time. References
are local to a grant. Unknown operations, extra arguments and attempts
to supply paths or commands in tool calls are rejected. The MCP server
implements the stdio tools subset with a
[2025-11-25 handshake](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)
or a [2026-07-28 request version](https://modelcontextprotocol.io/specification/2026-07-28/basic/lifecycle).
Keep requests within 16 KiB. One session accepts at most 1,024 lines.

## Check the terminal

Run `scripts/smoke.sh` to build both binaries and run a full dry-run job.
Then run `python3 scripts/terminal.py` from the repository root. It uses
temporary credentials, a loopback broker and pseudo-terminals. It also
competes for the same decision and discards the submission reply.

An optional Linux integration test uses a non-root Docker host account
and the locally available `rust:1.92-bookworm` image. Build both binaries
for that Linux environment, then run `python3 -B scripts/agent-accounts.py`.
The test starts short-lived containers with no external network, a
temporary directory for the socket and synthetic identities.

See [RFC-0012](rfcs/0012-terminal-and-agents.md) for the authority,
revocation and recovery rules.
