# Leave one experiment on a separate screen

A display can follow a single experiment through a private connection.
It needs its own key and the controller's public key. The member who
submitted the job chooses the fields, duration and neutral name shown
on screen. A viewer cannot ask for another job or issue a stop.

Use a build with `private_display_version: 1` in
`hearth -h --json`, on a [private controller](private-devices.md)
running with device control enabled. Review the controller's
[backup instructions](headless.md#upgrade-recover-or-remove) first.
A viewer needs no worker enrollment. The owner needs a working console
profile with the controller key pinned.

## Prepare the display

Use a separate OS account that cannot read a member's identity or the
owner's profile store. Do not copy a member home directory. A separate
profile name on its own provides no operating system isolation.
Use only a console role, with no identity or inbox configured.

Verify the HTTPS endpoint and full broker key with the operator.
Replace `PUBLIC_KEY` with that public value.

```sh
hearth setup plan --profile wall --role console \
  --set console.broker=https://broker.example \
  --set console.broker_key=PUBLIC_KEY --out wall.plan
hearth config diff --profile wall --plan wall.plan --local
hearth approve --profile wall --plan wall.plan
hearth setup apply --profile wall --plan wall.plan

hearth display request --profile wall --owner github:alice@lab.example \
  --out screen.json --json
```

Keep the ID and fingerprint. Send only `screen.json` to the experiment
owner. It contains public identifiers and a signed proof, so restrict its
distribution. The local key stays in the display's private Hearth home.
The request expires after 15 minutes. Generate a fresh request for each
additional job or extension of access.

## Choose what to share

Compare the full fingerprint with the display operator over a separate
channel. Check the job on the member console. Replace `FULL_HASH` and
`JOB_ID`. Granting access takes effect immediately.

```sh
hearth display grant --profile desk --request screen.json \
  --fingerprint FULL_HASH --job JOB_ID --alias trial \
  --fields counts --ttl-secs 900 --json
hearth display list --profile desk --json
```

| Fields | What the viewer may read |
| --- | --- |
| `phase` | Open, cancelled or closed |
| `counts` | Total, open, verified, audited and failed shards |
| `both` | Both of these groups |

Every view includes the approved alias, grant ID and fingerprint, field
selection, observation time and expiry. Avoid personal or sensitive
names. Use 1 to 24 ASCII letters, digits, underscores or hyphens.
No job ID, ledger, inventory, outputs or input manifest are returned to
the viewer. The owner can have up to 32 live grants. Choose 1 to 3600
seconds. An identical retry cannot extend the original grant.

## Open the view and end access

Use the display ID returned by `display request` in place of `ID`.

```sh
hearth display read --profile wall --id ID --json
hearth tui --profile wall --display ID
```

Use `--once` with the TUI for a single frame. The live view polls every
three seconds. **q** exits. It ignores ambient member credentials and
broker settings. The screen removes a snapshot on the first failed
refresh, at expiry or after six seconds without a verified response.
Keep both clocks synchronized. A missing observation says nothing about
whether work is still running.

On the member console, check the grant ID in `display list` and revoke it.

```sh
hearth display revoke --profile desk --id ID --json
hearth display list --profile desk --json
```

The controller rejects later reads. A viewer may have kept a copy of
what they already saw. Revocation does not cancel the experiment or
invalidate other displays. See the [authorization protocol](rfcs/0016-private-display.md).
