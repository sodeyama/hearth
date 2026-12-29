# Run a Guild

A Guild is a group whose operator registers members and runs a broker.
The broker holds the job queue, audit decisions, credit accounts and
artifacts. Workers ask their own broker for work over an outbound
connection. Keep the broker on loopback or a trusted private network.
Use TLS for traffic between machines. A signature authenticates a
request but leaves its contents visible on plain HTTP.

Use matching versions of [`hearth` and `hearthd`](installation.md) across
the group. The examples below use GitHub handles and a sample domain.
Replace both. Run each role in its own directory. Get the [examples](../examples)
from your checkout, the extracted release, or the Homebrew package.

## Join as a member

The commands here cover manual registration. Both parties can also
use [signed applications](introductions.md#apply-as-a-member) from
source to review the Guild's partners and verify a saved decision.

Ask the operator for the **Guild domain** and **broker URL**. The domain
is part of your identity. The URL is where the client connects. Create
one key per member. Never send the file to anyone.

```sh
mkdir -p "$HOME/.hearth"
chmod 700 "$HOME/.hearth"
export HEARTH_IDENTITY="$HOME/.hearth/member.key"
hearth keygen --handle github:alice --guild guild.tokyo-oss-lab.example --out "$HEARTH_IDENTITY"
```

Give the operator the public key printed by the command. After they
register it, set the URL. This example uses a broker on the same machine.

```sh
export HEARTH_BROKER="http://127.0.0.1:7717"
hearth balance
hearth
```

Your balance and `LIVE / online` confirm the connection. If you open
another terminal, set both environment variables again. With no overrides,
the client looks for `hearth.key` in the current directory and uses the
loopback URL above. [Terminal controls and agent access](terminal.md).

## Start a broker

Copy [guild.toml](../examples/guild.toml) into a private working directory.
Set the domain, review the approved runtimes and limits, and keep the data
directory across restarts. Verify each handle and key with the member
before registering it. Set `PUBLIC_KEY` to the exact public key they gave you.

```sh
hearthd member add --config guild.toml github:alice "$PUBLIC_KEY"
hearthd member list --config guild.toml
hearthd broker --config guild.toml
```

Register workers with their own handles and public keys. An audit needs
someone other than the writer. Plan for at least two workers besides the
requester, plus a third to resolve a disagreement. Cross-Guild generation
has [additional eligibility requirements](two-guilds.md#follow-one-job).

## Offer compute

Choose a configuration, copy it to `worker.toml` and edit it **before**
starting the worker. Point `identity` at the worker's private key and
`broker` at its home broker. Relative paths resolve from the config file.
Enable only runtimes you have reviewed. The broker must also approve
their exact references.

| Configuration | What it runs | Requirements |
| --- | --- | --- |
| [Dry run](../examples/worker.toml) | Deterministic placeholder output | No GPU or model download |
| [Apple silicon](../examples/worker-mlx.toml) | MLX | [uv](https://docs.astral.sh/uv/) and space for the runtime, weights and datasets |
| [Linux and NVIDIA](../examples/worker-cuda.toml) | vLLM in an isolated container | Docker, [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html) and space for the image and models |

Review the runtime list. For MLX or vLLM, install the selected runtime once.
On Linux, isolate the Docker account from your personal files.

```sh
hearthd runtime list
hearthd runtime install --config worker.toml
```

Start this command only when you want to accept work.

```sh
hearthd worker --config worker.toml
```

**Stop with Ctrl+C in the worker terminal.** The current shard goes
back to the broker. Add `--drain` at startup to exit when no work is
available. Quitting a separate dashboard leaves the worker running.
The worker keeps cached models and datasets in its data directory.

## Submit and publish

Copy [a small model job](../examples/gsm-hard-small.hearth.toml) or
[the dry-run job](../examples/dry-run.hearth.toml) to `job.hearth.toml`.
Set your own author, Guild and publication target. Check the license,
deadline, runtime, audit method and cost per shard before submitting.
The target must be a public repository you can publish to.

```sh
hearth validate job.hearth.toml
hearth submit job.hearth.toml
```

Set `JOB` to the returned ID. Open the job to follow verified and
audited shards, or use `hearth watch "$JOB" --jsonl` for events.

```sh
hearth tui --job "$JOB"
hearth status "$JOB"
```

Wait for the broker to assemble the artifact and show its digest. Fetch
verifies the downloaded file against that digest.

```sh
hearth fetch "$JOB" --out artifact.jsonl
```

Upload the exact file to the promised public repository. Include the
license from the manifest in the Hugging Face card or GitHub license
file. Set `REVISION` to the full commit hash on the default branch.
The following command reports an existing publication.

```sh
hearth publish "$JOB" --file artifact.jsonl --revision "$REVISION"
hearth status "$JOB"
```

If the path differs from the local filename, also pass `--path`.
The broker checks the publication before returning escrow. If a check
fails, correct the publication and report it again before the deadline.
An operator reviews cases the broker cannot decide.

```sh
hearthd publication list --config guild.toml
hearthd publication confirm --config guild.toml "$JOB"
```

Use `reject` in place of `confirm` when the report is wrong. A local
verdict against a member also opens a separate case. The Guild audits
every result from that member until an operator reviews the case. A
peer's verdict alone does not open a case at home.

```sh
hearthd member list --config guild.toml
hearthd member cases --config guild.toml github:bob
```

After review, use `hearthd member reinstate --config guild.toml github:bob`
to restore normal sampling if appropriate.

## Work with another Guild

The procedure below uses established manual peers. An
[introduction](introductions.md#introduce-two-operators) only records
mutual consent. Do not introduce a domain or key you plan to use as a
manual peer. The two mechanisms reserve their identifiers separately.

Follow the [two-Guild guide](two-guilds.md) to run both sides locally or share work with a Guild you know. Use the same version on both sides. Tell members first that the other Guild learns handles and public keys.

For a quick local test, two brokers exchange jobs, results and signed accounts over loopback. A worker talks only to its own broker. The [relay tests](../crates/hearth-daemon/tests/relay_http_tests.rs) check writing, scoring and payment. The [publication tests](../crates/hearth-daemon/tests/peer_publication_tests.rs) use a local file host. The [verdict tests](../crates/hearth-daemon/tests/peer_check_tests.rs) repeat a decision from saved records. These tests need no GPU or model download.

```sh
cargo test --locked -p hearth-daemon --test relay_http_tests --test peer_config_tests --test peer_publication_tests --test peer_check_tests
```

To borrow work, set `broker` and `credit_limit_ncu` in the other Guild's entry in [guild.toml](../examples/guild.toml). Omitting the limit keeps borrowing off in `hearthd`. Zero permits only repayment. Set `primitives` to restrict new work in both directions. Restart the broker after editing the file.

The broker checks for local work first. It then starts with the peer it owes the most after counting work in hand. It checks the job and any expected answers before asking for a lease. A successful receipt at home means the result is saved. The broker retries interrupted transfers after a restart. The other Guild still has to judge the work. Run `peer sync` to collect the payment.

A worker poll spends up to 40 seconds visiting peers. Each gets a share of the time left. The broker checks up to 16 jobs at a time. A manifest and its expected answers must fit in 64 MiB. The broker skips a larger job before downloading the dataset.

The working broker compares each published shard with the first signed list of verified outputs. It checks for every paid text, even when payment arrives later. Run `hearthd peer publications` to see what is pending or needs a decision. An open publication case stops new borrowing from that Guild.

For a configured peer, run these commands on each broker host. Use the other Guild's domain. Set `broker` to its URL for `jobs` and `sync`.

```sh
hearthd peer key --config guild.toml
hearthd peer jobs --config guild.toml guild.uni-circle.example
hearthd peer sync --config guild.toml guild.uni-circle.example
hearthd peer list --config guild.toml
hearthd peer account --config guild.toml guild.uni-circle.example > account.jsonl
```

- Run `peer sync` to read the other Guild's account until no new entry arrives. A visit has a five-minute deadline and accepts up to 64 MiB of account replies. A page already being saved can finish. If either limit or a lost connection interrupts it, run it again. It resumes after the last saved page. Each page, including the payments at local quotes, commits in one transaction. The broker keeps even entries it cannot match to a delivery. They pay nobody.
- `peer account` reads the saved copy offline, even if the broker key is lost. The first line holds the public key and the latest signed account with an empty list of entries. Each following line is one entry, in order. Put those entries back in the list to verify the account. Check the key against the one exchanged with the operator.
- In `peer list`, `owed` is what this Guild has ever promised the peer. `promised_by_peer` is what the peer signed. `earned` shows how much each member has earned from that peer before decay. None of these figures falls when the other Guild does work in return.
- `held` and `delivered` count local quotes, including deliveries the peer never acknowledges. An unused lease frees room when it expires or goes back. A signed 4xx refusal of the receipt ends the wait for a verdict. The delivery still counts. Only an operator can forgive a loss. For example, `hearthd peer write-off --config guild.toml guild.uni-circle.example 1.5` writes off 1.5 NCU if that much delivered work remains after our own debt and earlier write-offs. It changes neither account nor any member balance.
- `max_open_shards` limits how much work one peer can hold. It defaults to 16 and includes results waiting for a verdict. To end a peering, set `closing = true` and restart. The peer may still read shared jobs. Finish existing work and sync both accounts. Wait for `open_shards`, `working`, `pending_publications` and `publication_cases` to reach zero. An absent count means zero. Confirm with the other operator that both Guilds have their final signed accounts before removing the entry.
