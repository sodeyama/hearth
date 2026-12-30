# Join a Guild or introduce two Guilds

These commands are in the source checkout. Build both programs from the
same revision. The v0.1.0 release supports manual membership.

A member applies to one known Guild. A Guild operator confirms control
of the handle and key. An introduction between two operators is a
different operation. **None of these steps offers your GPU, publishes
capacity or authorizes an experiment.**

## Prepare

Back up the entire stopped data directory and keys before the first
open. Check the [upgrade procedure](headless.md#upgrade-recover-or-remove)
for the target schema. A broker limited to an earlier schema cannot
reopen the upgraded database.
After upgrading or changing partners, run the intended controller once
to record its audience. A restart can resume work. Schedule a maintenance
window, stop that controller and check its identity before deciding
applications or exchanging introductions.

Use a private authenticated and encrypted channel to exchange just the
documents. Check the broker public keys independently. Keep private keys
on their original machines. Avoid public issues, chat logs and shell
history for the documents. Use new output paths. Incoming files are
limited to 16 KiB and never supply a command or executable.

The examples use an operator's local `guild.toml` in the working
directory. Pass `--config PATH` on each operator command for another
file. For a saved controller profile use [the profile commands](#saved-controllers).
Never use an applicant's configuration. For a **new** Guild only,
`hearthd peer key` creates the broker key if missing. Restore the
original key of an existing Guild from a backup.

## Apply as a member

With an existing identity you can also [prepare and sign on a Mac](desktop.md#apply-to-a-known-guild).
Operators use the same review and decision commands for either method.

1. Ask the operator for the domain, broker URL, independently verified
   broker public key and current partner list. They can read it using
   `hearthd member audience`. This includes closing partners.
2. Use your existing identity. Only if this is your first identity,
   run `hearth keygen --handle github:alice --guild lab.example --out member.key`.
   Back it up privately. A lost key needs operator help.
3. Put the verified public key in `BROKER_KEY`. For a Guild with
   no partners, inspect the proposed audience and all terms locally.

```sh
hearth join plan --identity member.key --broker-key "$BROKER_KEY" \
  --no-partners --out application.plan
```

For a partnered Guild replace `--no-partners` with one
`--partner "other.example=$PARTNER_KEY"` per partner. Check every
domain and key before signing. Your Guild retains the signed application,
handle, public key, decision and approved audience even on refusal.
Partners may learn your handle and public key. Public inputs remain
public. You must publish experiment results under an approved open license.

4. Copy the reviewed reference into `REFERENCE` yourself. Sign the
   exact proposal and deliver only `application.json` to the operator.

```sh
hearth join sign --identity member.key --broker-key "$BROKER_KEY" \
  --plan application.plan --approve "$REFERENCE" --out application.json
```

5. The operator checks that the application is current, addressed to
   this Guild and matches the partner list. Verify control of the
   external account and compare the member key with the applicant by
   an independent channel. Confirm the reference printed by review.

```sh
hearthd member review --application application.json
hearthd member decide --application application.json --confirm "$REFERENCE" \
  --verified-handle github:alice --out decision.json
```

To refuse, replace `--verified-handle github:alice` with `--decline`.
A decline creates no account. A lost response can be recovered by
repeating the same decision with a new output path. It cannot create
a second balance or reinstate an account. If the list changed, obtain
a fresh signed application. Unsigned drafts grant no rights.

6. The applicant verifies the operator's reply against the original
   application. After approval and controller restart, check current access
   with the known HTTPS broker URL in `BROKER_URL`.

```sh
hearth join verify --identity member.key --broker-key "$BROKER_KEY" \
  --application application.json --decision decision.json
hearth balance --identity member.key --broker "$BROKER_URL" --json
```

A verified decision can be a refusal. Even a verified approval only
reports a past decision. The live balance request checks access today.

### Keep the audience off the command line

Use `--pins-stdin` instead of `--broker-key`, `--partner` and
`--no-partners` to pass one object per call. This is the same
offline process. Keep these files in a private directory. Replace
all placeholders with independently checked **public** keys.

For the plan, prepare `audience.json` with the complete list.

```json
{
  "guild": "lab.example",
  "broker_key": "KEY",
  "partners": [
    {"domain": "east.example", "key": "EAST_KEY"}
  ]
}
```

Only use `"partners": []` if the operator confirms there are none,
including closing partnerships. Use `broker.json` for signing and
verifying the decision. The audience is already in the plan.

```json
{"guild": "lab.example", "broker_key": "KEY"}
```

```sh
hearth join plan --identity member.key --pins-stdin \
  --out request.plan --json < audience.json
```

Check the applicant, member key, home, every partner key, expiry and
publication terms yourself. After review, set `REFERENCE` to the full
reference. Only send the resulting signed application to the operator.

```sh
hearth join sign --identity member.key --pins-stdin --plan request.plan \
  --approve "$REFERENCE" --out request.json --json < broker.json
```

When the separate decision arrives, check it against that application.

```sh
hearth join verify --identity member.key --pins-stdin \
  --application request.json --decision reply.json --json < broker.json
```

Successful verification also covers a refusal. Check `decision` for
`approve` or `decline`. Neither case reports current access. Each object
must fit in 8192 bytes. For larger audiences use the original flags in
a private session. Never omit a partner to shorten the list. The plan
output is sensitive. Neither input nor output belongs in an agent log.

## Introduce two operators

Use two independent data directories. In the following exchange,
**West** and **East** have checked each other's domain, key and canonical
HTTPS origin. There is no automatic discovery or network connection.
A reference covers both origins, domains, keys, protocol, ID and time
window. The proposal expires within 24 hours unless activated.
Each broker allows up to 32 pending proposals including those waiting
for confirmation.

West proposes, then reviews the document. Issuing it alone grants nothing.

```sh
hearthd invite propose --origin https://west.example/ --peer east.example \
  --peer-key "$EAST_KEY" --peer-origin https://east.example/ --out offer.json
hearthd invite review --document offer.json --peer-key "$EAST_KEY"
```

Each operator personally compares the terms and sets `REF` to the
verified reference. Use separate output paths. Transfer each file in
the final column to the next operator. The table assumes the same file
names on both hosts.

| Operator | Operation | Input | Expected local phase | Output |
| --- | --- | --- | --- | --- |
| West | `approve` | `offer.json` | Pending | `west.json` |
| East | `review` then `approve` | `west.json` | Agreed | `east.json` |
| West | `exchange` | `east.json` | Active | `west-ack.json` |
| East | `exchange` | `west-ack.json` | Active | `east-ack.json` |

Example on East after receiving `west.json` and checking the West key.

```sh
hearthd invite review --peer-key "$WEST_KEY" --document west.json --json
hearthd invite approve --peer-key "$WEST_KEY" --document west.json \
  --confirm "$REF" --out east.json --json
```

Use the same options for `exchange`. It cannot sign a missing local
approval. Two approvals are committed before either operator's
confirmation is returned. A crash between these writes leaves both
approvals in storage. Repeat the last operation with a new output path.
Confirmations must arrive in time for first activation. An active
agreement then survives the expiry of its invitation.

### Inspect, end and recover

Inspect a private copy on a terminal with the local and remote public
keys. Press **d** for full keys and origins, **j/k** to scroll or **q**
to leave. Add `--once` for plain text. This view reads one file.
A saved copy cannot establish either broker's current state.

```sh
hearth tui --invitation east.json --guild east.example \
  --broker-key "$EAST_KEY" --peer-key "$WEST_KEY"
hearthd invite show --id "$ID" --out recovered.json --json
hearthd invite end --peer-key "$WEST_KEY" --document recovered.json \
  --confirm "$REF" --out ended.json
```

For [Mac review](desktop.md#check-an-invitation), enter the same keys
in **Network → Membership, invitations and LAN → Signed file**.
For a local tool, provide a single JSON
object of at most 1,024 bytes on standard input and close the stream.
Use `broker_key` for the local public key and `peer_key` for the remote
public key. Do not mix this option with key arguments. Use a pipe or
a redirected file. An interactive terminal returns an input error.
For example, put this object in `checked-pins.json`, replacing both
placeholders with independently verified public keys.

```json
{"broker_key":"EAST_KEY","peer_key":"WEST_KEY"}
```

```sh
hearth tui --invitation east.json --guild east.example --pins-stdin --once --json < checked-pins.json
```

Check for success and a version 1 reply before reading `data`. Each side
has a SHA-256 fingerprint of the public key text including its `ed25519:`
prefix. Compare `reference` with the operators' records. The `inspected`
and `expires` timestamps use Unix seconds. Both `live` and `work_access`
are false, even when the phase is `active`. An invalid file or key pair
returns no evidence.

Use the invitation ID from `terms.id` in `ID`. Send the signed end
to the other operator for `exchange`. This action is a cancellation
or decline before activation and a withdrawal afterwards. It closes
locally before delivery. The remote side can remain unaware of a
withdrawal during an outage. A later approval cannot reopen it.
Reconnecting requires a new invitation and both approvals.

`introduction/1` only exchanges proof of consent. Even two active
records provide no job listing, lease access, audit vote, credit or
settlement. The JSON field `work_access` stays false. Keep established
manual peers unchanged. Their existing contracts, receipts and accounts
are independent. An introduced domain or key, including a historical
one, cannot be entered as a manual peer.

## Saved controllers

On the controller host, use the profile owner's account. A delegated
configuration token, agent handoff or display grant provides no operator
rights. A shell running as the operator has that operator's privileges.
Keep such shells away from untrusted automation. Stop the controller
before using these commands. Leave device control enabled in its profile.

| Local Guild file | Example profile named `lab` |
| --- | --- |
| `hearthd member audience` | `hearth operator --profile lab audience` |
| `hearthd member review` | `hearth operator --profile lab member-review` |
| `hearthd member decide` | `hearth operator --profile lab member-decide` |
| `hearthd invite ACTION` | `hearth operator --profile lab ACTION` |

Use the same action options, omitting `--config`. Add `--json` to
the profile commands for a versioned reply with a profile revision.
The full offline reference is available through `hearth -h --json`.
Keep the decision, confirmations and files private.

See [RFC-0021](rfcs/0021-signed-introductions.md) for the signed records,
time limits, compatibility and recovery rules.

The [separate capacity approval](capacity.md#separate-operator-agreement)
applies only to an isolated test. Exchanging invitations never advertises
a machine or permits work.
