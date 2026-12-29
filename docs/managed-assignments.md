# Review assignments to your own machines

**Source builds only.** The private assignment queue is an isolated
implementation of [RFC-0020](rfcs/0020-managed-assignments.md). You can
review a draft offline or inspect work in a provisioned test queue.
Managed intake stays off. The public release has no managed queue.
Normal experiments still use [the Guild workflow](guild.md).

## Choose devices

A console needs the [owner profile](private-devices.md) and a controller
with private device control enabled. Both builds must support managed
observations. Check capabilities in `hearth -h --json`. A signed enrollment
is distinct from a control-only pairing. Pairing a device or completing
a CPU rehearsal cannot enroll it for managed execution.

```sh
hearth managed inventory --profile desk --json
hearth managed inventory --profile desk --out machines.json
```

An empty list is normal without separately enrolled execution keys.
The CLI cannot grant that permission. The inventory file is a private
snapshot. Keep its salt with this draft and export a new file for
another experiment. A device row gives no guarantee of capacity,
availability or current consent.

Use an unsigned `hearth/v1alpha2` template with exactly one named writer
matching the account in that inventory. Use no external scorers. Replace
the value of `scheduling.assignment.device_scope` with the literal
`"@owner_devices@"`. The scope is the only variable in the template.
See the [assignment rules](rfcs/0011-scoped-assignments.md) for the
remaining fields. Keep the original signed files separate.

```sh
hearth tui --managed-draft draft.toml --inventory machines.json
hearth managed preview draft.toml --inventory machines.json --device "$FIRST" --json
hearth managed preview draft.toml --inventory machines.json --device "$FIRST" --device "$SECOND"
```

Use the full device IDs shown by the inventory. In the terminal, arrows
move, Space toggles a device, 1 keeps only the current device and x
clears the selection. Enter shows the review. Esc returns to selection.
Use `--select ID` for each initial choice and `--once` for plain text.
There is no implicit target. Changing the devices, their generation,
the salt or any other manifest byte changes the proposed job.

Check the two components of the NCU estimate. Writing is priced per
shard. The audit estimate covers two likelihood scores for every shard,
using the actual size of the last shard. Long answers can reduce the
sample. A third score can cost more. This estimate neither reserves a
balance nor sets a spending limit. A preview cannot sign a manifest,
admit a job or enable a worker.

## Follow one experiment

Supply a job ID from the private queue. An unsigned preview has no
observations. The console reads the exact identity, endpoint and pinned
controller key from its profile. No live device choices are inferred
from an old inventory file.

```sh
hearth managed status "$JOB" --profile desk --json
hearth tui --profile desk --managed "$JOB"
hearth tui --profile desk --managed "$JOB" --once
```

Use `[` and `]` to move between pages, j and k to scroll and q to exit.
The status command returns up to 64 consecutive shards, with the next
zero-based offset in `next`. Pass that offset to `--from`. Counts cover
the entire job at the time of that read. A later page can have newer
totals. Reopen the same ID after disconnecting.

| State | Evidence |
| --- | --- |
| Waiting | No assignment yet. |
| Assigned | The controller granted work. It has no start report. |
| Start reported | The worker signed a start for this attempt. Present GPU use is unknown. |
| Awaiting return | Stop requested or permit expired. The slot remains held. |
| Retry | The controller recorded return and reconciliation. A new grant uses a higher attempt number. |
| Pending audit | The result and handback were accepted. Independent verification is outstanding. |
| Exhausted | The retry limit was reached. No verification was inferred. |

## Give one tool a limited observation

Keep the inventory, owner JSON, raw job IDs, identity and private profile
out of the tool environment. The owner can export a fresh file for one
reader. A copy expires after 15 minutes and cannot be recalled.

```sh
hearth managed handoff "$JOB" --profile desk --out reader.json
printf '%s\n' '{"op":"hearth_list_jobs"}' | hearth agent --summary reader.json --json
```

The existing read-only agent and MCP tools see an opaque reference and
aggregate progress. Pending audits count as open work. They receive no
identities, device IDs, job text, prices, signing authority or stop
controls. Isolate tools from owner credentials and the owner's terminal.
