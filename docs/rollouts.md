# Plan a rollout from a pinned example

**Build from source.** A rollout asks a model for several answers to each
question and checks the numbers against the answer key. The two built-in
experiments use 1,319 public GSM-Hard questions. They differ in pinned
model, required memory and suggested generation settings. View the exact
inputs, model revisions, runtime digests, supported licenses and defaults
without opening a member connection.

```sh
hearth rollout --catalog --json
hearth rollout -h
```

## Prepare one request

Save a JSON document as `request.json`. Use your own public handle and
Guild domain. Select a public output repository you control and a license
you can grant. Example names below have no authority.

```json
{
  "model": "qwen-0.5b",
  "dataset": "gsm-hard",
  "name": "Four answers per question",
  "author": "github:reader",
  "guild": "lab.example",
  "license": "CC-BY-4.0",
  "publish_target": "hf://datasets/reader/results",
  "rollouts_per_prompt": 4,
  "max_tokens": 512,
  "shard_size": 100,
  "mode": "guild"
}
```

Use a regular file or pass `--input -` to read up to 8 KiB from stdin.
The input is a complete specification. Extra fields, unknown models and
invalid limits are rejected. Model IDs are `qwen-0.5b` and `qwen-7b`.
The dataset, item count, input columns and built-in numeric verifier are
fixed. The editor never asks for a script, password or private key.

## Review the quote

```sh
hearth rollout --input request.json --json
```

The example covers 14 shards and 5,276 answers. The price includes
generation and an estimate for auditing. The local Guild template uses
its spot-check rate. A named or automatic roster requires an audit for
every shard, including the shorter last shard. Extra scoring may change
the total. The Guild determines collateral when it admits a job. Neither
the estimate nor the draft enforces a spending limit.

| Mode | Who may generate answers | File produced |
| --- | --- | --- |
| `guild` | Any eligible writer in the local Guild | Ordinary v1alpha1 manifest with peer sharing off |
| `named` | One other member | Incomplete v1alpha2 template for member selection |
| `automatic` | Only listed members | Incomplete v1alpha2 template for an explicit roster |

## Save and validate

Use a fresh destination. This command does not replace an existing file.
Check the digest in both responses. Inspect the full file before any
separate decision to submit or sign it.

```sh
hearth rollout --input request.json --out draft.hearth.toml --json
hearth validate draft.hearth.toml --json
```

The validation above applies to **guild** only. For **named** or
**automatic**, set the intended mode in a separate request and save
the resulting template. Complete the [private member selection](member-rosters.md)
using exact, currently visible slots. For example, with one named writer
and an already configured console profile, use

```sh
hearth rollout --input named.json --out named.template.toml --json
hearth network --profile desk list
hearth network --profile desk draft --template named.template.toml \
  --slot "$SLOT" --out named.hearth.toml
```

Keep member and broker pins private. Check every key through a trusted
channel. A selected slot identifies a member and confers no access to
a particular machine. Use the [device workflow](managed-assignments.md)
for your own machines. No step above submits a job, signs a job, reserves
capacity or publishes an artifact.
