# Choose who may write an experiment

**Source builds only.** You can create and verify an unsigned draft and
a separate approval. These commands cannot submit a job, reserve a GPU
or change your balance. They are separate from the
[owner-only device preview](managed-assignments.md).

| Intended writer | What the draft must contain |
| --- | --- |
| One other member | `mode = "named"` and exactly one writer. If that member is unavailable the request must wait. |
| Any member in an explicit set | `mode = "automatic"` and 1 to 32 distinct writers. Nobody else, including a local worker, can be substituted. |
| Your own machines | Use `hearth managed preview` and a private device commitment instead. |

## Prepare a file

Start with a declarative `hearth/v1alpha2` manifest. Use public pinned
inputs and runtime digests, a positive memory requirement and cost,
likelihood auditing on every shard, an approved license and an open
publication destination. Do not include `peers` or `device_scope` in this
form. The template ends with an explicit policy, for example

```toml
[scheduling.assignment]
mode = "named"
score_guilds = []
```

To choose from [current offers](capacity.md) in your Guild, leave the
writer entries out of the template. Start on your pinned member console.

```sh
hearth tui --network --profile desk --draft-template base.toml --draft-out job.toml
```

Move with **j** or **k**, open details with **Enter**, return with **b**.
Press **Space** to select a member or remove that member. Use **x** to
clear the selection before changing page. Choose from one page at a
time. Press **W** to recheck and save. If a selected row disappears,
start again with a current view. The output is a new private file.
No machine alias, execution key, slot or private device ID is copied.

The equivalent CLI command accepts repeated `--slot` options. The
console checks each selected slot directly before writing the file.

```sh
hearth network --profile desk draft --template base.toml --slot "$SLOT" --out job.toml
```

A busy slot can identify an intended writer. It offers no immediate
availability. A listing is a member report. Verify the real person's
identity and all public keys independently.

For offline planning you can add each writer directly in the complete
file. Replace these placeholders with verified public keys.

```toml
[[scheduling.assignment.writers]]
guild = { domain = "lab.example", key = "BROKER_PUBLIC_KEY" }
member = "github:jo@lab.example"
key = "MEMBER_PUBLIC_KEY"
```

Use the same Guild table format inside `score_guilds`. Allow at most
eight distinct peer Guilds to score local work. This permission grants
no generation rights. A peer's writing must be audited at home. Check
the eligibility of at least three independent home auditors before
considering that assignment. The offline workflow cannot check this.

## Review, sign and check

An agent working without member credentials can run the first command
on the exact file. Provide only the intended public pins and a manifest
you are willing to disclose. No plan, credential or approving signature
should be placed in the public repository.

```sh
hearth scope plan job.toml --requester "$MEMBER" --member-key "$KEY" \
  --broker-key "$PIN" --json
```

Read the original file including any comments. Check the full roster,
operators, audit disclosures, publication contract and estimated NCU.
The estimate covers writing and ordinary audits. Extra scores and
disputes can change the total. The operators and recipients who see
the file can see the entire roster. Check the status and outstanding
obligations of an earlier job before approving any replacement.

Only the requester handles the private key. Check the exact reference
on the owner's machine. Sign the original file and the review statement.

```sh
hearth scope sign job.toml --identity private.toml --broker-key "$PIN" \
  --confirm "$REFERENCE" --out approval.json
hearth scope verify job.toml --requester "$MEMBER" --member-key "$KEY" \
  --broker-key "$PIN" --approval approval.json --json
```

Keep both files. Even a different final newline changes the job ID and
requires a new approval. A changed controller key at the same domain
also requires a new review, even if the job ID stays the same. Verification
requires independent public pins. Never rely on keys recovered from the
approval itself. A valid signature alone does not establish membership,
capacity, consent from a writer or entitlement to an audit.

See [RFC-0023](rfcs/0023-member-rosters.md) for the byte and key checks.

## Separate consent to stage or close a job

A signature on a reviewed file is not an instruction to submit it. In
the isolated trial a requester who intends to stage that exact file
may sign a short-lived authorization. Keep the requester credential
on the signing machine.

```sh
hearth scope prepare-stage job.toml --approval approval.json \
  --identity private.toml --broker-key "$HOME_PIN" \
  --confirm "$REVIEW" --out stage.json --json
```

Read the new `reference` from this response. It identifies one
particular stage. To authorize closing that stage, use the new reference
and the same manifest and approval.

```sh
hearth scope prepare-close job.toml --approval approval.json \
  --identity private.toml --broker-key "$HOME_PIN" --stage stage.json \
  --confirm "$STAGE" --out close.json --json
```

Each command writes one new private file. A controller must receive
the respective statement within one minute. Protect it as an instruction
authorized by the requester. A stage submitted earlier can still be
closed using a fresh close authorization. Neither command makes a network
request or reports acceptance. Check `applied`, `submitted` and
`reserved`, all false here. The isolated controller tests exercise
acceptance and closure. No production submission path accepts these
files, and preparing a close does not stop a running worker.

[Selection and proof of return](rfcs/0024-scoped-selection.md) describe
how the controller checks permissions. A dry choice carries no runnable
permit or NCU credit.
