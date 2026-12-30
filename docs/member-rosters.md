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

## Check provider limits

Before offering your machine, try an example with the member who
would request the work. Use fictional values. This offline calculation
never queries a broker, edits a profile or reserves a slot. It works
without an identity. Only `rl.rollout` across two Guilds is supported.

Save the example as `scenario.json` or pipe the object to
`hearth scope limits --input - --json`. The input limit is 8 KiB.

```json
{
  "version": 1,
  "provider": "west.example",
  "requester": "github:reader@east.example",
  "primitive": "rl.rollout",
  "price_ncu": 0.20,
  "attempts": 3,
  "owner": {
    "recipient": "github:reader@east.example",
    "primitive": "rl.rollout"
  },
  "operator": {
    "peer": "east.example",
    "primitive": "rl.rollout",
    "max_open": 3,
    "exposure_ncu": 0.40
  },
  "account": {
    "delivered_ncu": 0,
    "owed_ncu": 0,
    "written_off_ncu": 0,
    "held": []
  }
}
```

```sh
hearth scope limits --input scenario.json --json
```

Read `data.fit` and `data.reason` even when the command succeeds.
Here the provider could carry **two** quotes. A third would bring
the total to 0.60 NCU, so the result is `2` and `exposure_limit`.
Set `max_open` to 1 and the count stops at 1 with `concurrent_limit`.

1. The owner must name the exact requesting member. The operator
   must name that member's Guild. Both must allow the requested work.
   Omitting either rule blocks all attempts.
2. Omitting `operator.exposure_ncu` blocks even repayment. Set it to
   zero to allow repayment only. An empty account then fits no quotes.
   With `owed_ncu` of 0.40 and no other entries, two quotes fit.
3. Use nonnegative amounts from the provider's perspective. Include
   closed deliveries only. Write-offs cannot exceed deliveries. Add
   every held quote for the same Guild, across jobs, in order with its
   original terms. For example, set `held` to
   `[{"price_ncu":0.10,"max_open":2,"exposure_ncu":0.30}]`.
   With the other example values unchanged, one new quote fits.
4. The smallest count and credit limits remain in force. The check
   tries 1 to 32 quotes at one positive price, with no releases or
   payments in between. It stops at the first refusal. `all_fit`
   covers only the requested attempts.

A manual peer's `max_open_shards` covers the opposite direction,
when another Guild carries our work. Keep invited Guilds separate
from manual peers. The [scenario](rfcs/0030-provider-limits.md) cannot
supply signed terms, actual consent, audit coverage or live capacity.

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

## What the automatic trial decides

A provider can use `Broker::pull_scoped_trial` from the local trial
harness. Each willing station polls for one approved job. The broker
chooses the shard. A station cannot specify it. Multiple signed offers
can race on the same remaining shard. A named request waits for its
one approved writer. An automatic request admits any listed writer
who independently meets the current requirements.

| Result | What the caller knows |
| --- | --- |
| `Waiting` | No shard was available on admission. The signed decision consumes this poll. Return the unused local hold. A later opening needs a fresh offer, hold and poll. |
| `Reserved` | The provider has a bid but another worker may already hold the last shard. Reconcile this bid explicitly. |
| `Deferred` | The home has a choice without a newly confirmed budget. A reason, if present, is an aggregate such as insufficient auditors. |
| `Committed` | The two trial stores confirmed the budget for this one choice. Separate rehearsal approval is still required. |

The first provider bid binds the exact operator terms even when the
response is lost before selection. Using different terms on retry
cannot revise a bid. Earlier requests under §9 keep their own procedure.

An error can occur after a durable write. Retry with the original poll,
not a replacement station. If consent or time no longer permits a retry,
recover the original bid and reconcile the no-start return. Do not
free a slot on silence. No outcome here has permission to run a GPU,
spend NCU or publish an artifact. See [the ordered steps](rfcs/0024-scoped-selection.md#12-advancing-a-private-poll).

## Check an isolated trial download

A trial uses disposable test credentials and independent local stores.
The signed request below gives the controller permission to retrieve the
artifact for **one reviewed manifest**. The controller has one minute
to receive it. Run the command on the requester's machine with the
original approval and the full review reference from `hearth scope plan`.

```sh
hearth scope prepare-fetch job.toml --approval approval.json \
  --identity private.toml --broker-key "$HOME_PIN" \
  --confirm "$REVIEW" --out fetch.json --json
```

The response says `fetch_prepared`. Keep the authorization private.
The command writes one new file and never initiates a download. The
isolated integration test passes the signed instruction to the home
controller in process. Production brokers do not accept these requests.

After receiving the artifact and signed home receipt from a rehearsal,
check both offline with independently obtained public keys.

```sh
hearth scope verify-download job.toml --approval approval.json \
  --requester "$MEMBER" --member-key "$KEY" --broker-key "$HOME_PIN" \
  --receipt receipt.json --artifact output.jsonl --json
```

An ordinary estimate reserves writing and two scores. The first two
opinions may disagree while a third falls within tolerance of both.
All three then contribute to the verdict and can earn a scoring credit.
The provider's Guild receives only the writer's share in its trial
journal. Never use the ordinary estimate as a spending ceiling.

A match returns `trial_bytes_match`, the SHA-256 of the exact file,
its byte length, row and shard counts, and the deadline computed from
original completion. Reformatting JSON or changing a line ending can
break the match. A match verifies the approval, receipt and local bytes.
It does not independently repeat the scientific audit, confirm a public
upload, or settle a production account. The output omits the answers
and roster. The inputs still contain private material. Only give an
agent access to files you intend to disclose.

### Replay both directions from source

Run the following in a checkout on macOS or Linux. Use binaries and
library code from the same checkout. The test creates new Guilds in
temporary directories, swaps the requester and provider roles and
leaves existing profiles alone.

```sh
cargo build --locked --workspace --bins
HEARTH_BIN_DIR="$PWD/target/debug" cargo test --locked -p hearth-daemon \
  --lib signed_cross_guild_ -- --ignored --nocapture --test-threads=1
```

If you use a custom Cargo target directory, use its absolute debug path.
The CLI handles applications, operator decisions, invitations and
signed files. The test connects the two controller libraries directly.
The two-person case can agree to an introduction and must wait for
auditors. With the required reviewers available, one direction names a
single writer and the other allows two. The test checks four shards,
lost replies, restart, two votes per answer, the paired journals and
the final digest. Machine proofs, outputs and public observations are
fixtures. Nobody receives spendable credit.

The CPU checks use both pinned runtime references. They never load a
model. A separate test can record the answers and two scoring passes
locally before opening any trial reservations. Use a private idle GPU,
a disposable `HEARTH_WORKER_DATA` and the matching fixed runtime with
the exact [cached model](../crates/hearth-daemon/src/broker/managed/tests/scoped/recordings.rs).
On Apple silicon use MLX.

```sh
HEARTH_BIN_DIR="$PWD/target/debug" HEARTH_WORKER_DATA="$CACHE" \
  cargo test --locked -p hearth-daemon --lib local_mlx_recordings_ \
  -- --ignored --nocapture --test-threads=1
```

On a dedicated Linux host with an NVIDIA GPU, use the pinned vLLM
image, its installed driver and the same cached revision. Allow enough
time for 24 model invocations and for confirmed cleanup. Each invocation
has a 75 second timeout. Keep this host exclusive throughout the test.

```sh
HEARTH_BIN_DIR="$PWD/target/debug" HEARTH_WORKER_DATA="$CACHE" \
  cargo test --locked -p hearth-daemon --lib local_vllm_recordings_ \
  -- --ignored --nocapture --test-threads=1
```

Expect one passing recording test on the matching platform. Check for
four shards, 48 rows and a verified digest in each direction. Compare
a file only with its own receipt. These are separate single-host runs
with test identities, two local scoring passes, simulated custody and
simulated publication. No remote job or independent auditor is involved.

The trial follows the [budget checks](rfcs/0025-scoped-budget.md),
[evidence requirements](rfcs/0026-scoped-evidence.md) and
[separate journals](rfcs/0027-rehearsal-journals.md). The fixed
runtime cannot take a trial selection as a runnable grant.
