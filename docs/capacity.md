# Share one generation slot with one member

Use a matching source build for both the console and the private
controller. A clean installation advertises nothing. Open the directory
as a member of the same Guild using a [pinned console](setup.md).

```sh
hearth tui --network --profile desk
hearth network --profile desk list --json
hearth network --profile desk show "$SLOT" --json
```

| What you see | What it means |
| --- | --- |
| 1/1 free | The owner reported one free generation slot. You still need permission for work. |
| 0/1 busy | The offer is visible but busy. |
| No matching advertisement | This viewer has no current match. A different viewer may see something else. |
| Offline | A fresh signed view could not be obtained. Check your profile, controller and clock. |

Use **j** and **k** to move, **Enter** to check one slot directly and
**b** to go back. **[** and **]** move between pages. **r** rechecks
now and **q** exits. The console reads every 15 seconds while online.
An open view can retain a row until the next read or expiry. Use
`--once` to take a static snapshot. Check `expires_ms` before treating
JSON as current. No command on this screen selects a writer for work.

Each list returns at most 100 visible entries. Pass `list --after "$NEXT"`
with the opaque value in `directory.next` when present. The totals on
screen cover that page. Use the optional [writer selection](member-rosters.md)
to prepare an unsigned experiment in a private file. You can make up to 120 reads per minute,
including direct checks. Keep the list private. Do not give a console
profile or its member key to an AI tool.

## Offer a slot in the isolated trial

Check `hearth managed inventory --profile desk --json` as the owner.
The trial requires a registered execution key, a current device report
and an approved runtime on a controller with device control enabled.
Pairing a device only for reporting does not satisfy these conditions.
There is no general-purpose enrollment or intake command for this trial.
An empty inventory is expected on a new installation.

Use the exact device ID and generation from that inventory. Independently
check the intended viewer's member ID, Guild and public key. Use a label
that does not identify the physical host. A repeated label, runtime and
amount of memory can link otherwise separate offers. Omit `--memory-gib`
to keep that amount private. Use a new private file for each plan.

```sh
hearth network --profile desk plan --device "$DEVICE" --generation "$N" \
  --viewer "$MEMBER" --viewer-key "$KEY" --runtime "$RUNTIME" \
  --memory-gib 8 --state accepting --label Studio --out slot.json
```

Review the exact label, member and operator keys, state and runtime.
The local operator can see them too. Keep `slot.json` with the owner.
It contains private machine identifiers. A viewer receives an opaque
slot, member and public keys, approved fields, observation times and
counters. No paired device ID, execution key or private pool identifier
appears in the response.

Confirm the complete reference before the displayed deadline.

```sh
hearth network --profile desk share --plan slot.json --confirm "$REFERENCE"
```

Report a **new observation** every 15 seconds while you intend to share.
Use `accepting` or `busy`. Start with sequence 2 and increase it on each
refresh. Do not automate renewal from an old observation. The command
does not measure your GPU or keep a background worker alive.

```sh
hearth network --profile desk refresh --plan slot.json --confirm "$REFERENCE" \
  --sequence 2 --state busy
hearth network --profile desk withdraw --plan slot.json --confirm "$REFERENCE"
```

The next successful read after withdrawal omits the row from both list
and detail. The owner must approve a new plan to restore it or change
the label, runtime or memory amount. A report expires within 45 seconds
and can end earlier when the device goes stale. A stop, controller
restart or clock discontinuity invalidates prior live observations.
Removing a listing never returns a lease or stops an active runtime.

## Separate operator agreement

A signed [introduction](introductions.md) grants no capacity access. On
an isolated, stopped controller, inspect the locally active invitation
using `show`. Check both domains, keys and the full invitation reference.
Each operator may sign a separate approval for at most 15 minutes.

```sh
hearth operator --profile control capacity --id "$ID" --peer "$PEER" \
  --peer-key "$PEER_KEY" --confirm "$REFERENCE" --out access.json
```

For a file-based controller use `hearthd invite capacity --config guild.toml`
with the same remaining flags. An approval cannot expose any row on its
own. In the two-broker trial a provider must authorize one viewer under
the exact pair of current approvals. Both operators can see that
exchange. Replacing either approval requires fresh consent.

Cross-Guild reads currently run only inside the isolated two-broker
test. There is no public listing, remote transfer command or implicit
connection to any origin in an invitation. The console commands above
use the local Guild. See [RFC-0022](rfcs/0022-viewer-capacity.md).
