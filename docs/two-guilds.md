# Try two Guilds

Use the same checkout on both sides. This is a protocol draft for people who know each other. Keep the brokers on a private network or on loopback.

## On one machine

From the repository root, run the HTTP tests. They need Rust and the workspace dependencies. They start two local brokers with temporary keys and databases. The relay tests use a test model. The publication tests serve files locally.

```sh
cargo test --locked -p hearth-daemon --test relay_http_tests --test peer_config_tests --test peer_publication_tests
```

For a real model, first follow the [worker setup](../README.md#run-a-guild) for Apple silicon or NVIDIA. The smoke test prepares the model and a small dataset. Run both commands from the same checkout.

```sh
export HEARTH_WORKER_DATA="$PWD/target/smoke-gpu"
scripts/smoke.sh --gpu
cargo test --locked -p hearth-daemon --test two_guilds_gpu_tests -- --ignored --nocapture
```

The [second test](../crates/hearth-daemon/tests/two_guilds_gpu_tests.rs) starts fresh brokers. One member writes for the other Guild, then scores a text on a second job. Look for 48 lines per job and cumulative earnings of 0.20 and 0.40 NCU after reopening the database. The test downloads the artifacts from the requesting broker. A local server stands in for Hugging Face. No results are posted online. The model and dataset stay in `HEARTH_WORKER_DATA`.

## With another operator

Suppose Tokyo has a job and Circle has an idle worker. Each operator needs a separate [guild.toml](../examples/guild.toml), data directory and Guild domain. Use different ports on one host. Register members and install a compatible runtime as in [Run a Guild](../README.md#run-a-guild). The dry-run worker cannot score a real job. Use a different key and handle for each member. Circle's worker must have a different public key and handle from every Tokyo member. Handles are compared without regard to case.

1. Tell members that the other Guild learns handles and public keys. Each operator runs `hearthd peer key --config guild.toml` and sends the printed public key to the other operator. Keep the private key with the database.
2. Add a `[[peers]]` entry on each side. Use the other Guild's domain, public key and broker URL. Both operators should be able to read each other's accounts. The URL must be reachable from the other broker.
3. On Circle, set a finite `credit_limit_ncu` you can afford to lose. The example below allows two shards at 0.2 NCU each on an empty account. Zero allows work only to repay a debt. Omit the limit on Tokyo to lend work only. A nonempty `primitives` list limits new leases in both directions. Omit it to allow all kinds of work.
4. Restart both brokers with `hearthd broker --config guild.toml`. Keep both data directories across restarts. Each worker still talks only to its own broker.

Circle's entry for Tokyo might look like this. Replace the example values.

```toml
[[peers]]
domain = "guild.tokyo-oss-lab.example"
broker = "https://hearth.tokyo-oss-lab.example"
public_key = "ed25519:<Tokyo's public key in hex>"
credit_limit_ncu = 0.4
primitives = ["rl.rollout"]
max_open_shards = 16
```

## Follow one job

1. On Tokyo, have at least three different eligible members besides the requester ask for work in the last day. They must offer the job's runtime, primitive and memory. Run `hearthd worker --drain --config worker.toml` for each while the queue is empty. Leave them idle until Circle gets a shard. A peer can score a local text only if three such local workers remain after excluding its author.
2. The requester copies the [sample job](../examples/gsm-hard-small.hearth.toml), sets their own author, Guild and publication target, keeps `audit = "likelihood"` and adds `peers = true` under `[scheduling]`. Shared jobs have at most 100,000 shards. Use `hearth submit job.hearth.toml` with the requester's identity and broker.
3. On Circle, run the commands below. The job should appear in the list. Start the worker while Circle has no local work. Tokyo reserves the cost of audits, so it needs room in the requester's account.
4. Start Tokyo's local workers again to score the result and finish the job. On Circle, run `peer sync` again after a verdict. Check `earned` in `peer list`. A receipt at Circle only means the result was saved there.
5. In Tokyo, [fetch the artifact](../README.md#run-a-guild), put it in the public repository under the promised license, then report the file and full commit with `hearth publish`. This command reports a publication. The requester uploads the file separately.

```sh
peer=guild.tokyo-oss-lab.example
hearthd peer jobs --config guild.toml "$peer"
hearthd worker --drain --config worker.toml
hearthd peer sync --config guild.toml "$peer"
hearthd peer list --config guild.toml
```

## Check the publication from Circle

The broker follows each job from the first delivery, including a score. It keeps the first list of verified outputs in shard order. Every paid text must match its own position, even if the payment arrives later. The broker reads the public file and checks each part as it arrives. A job with no verified output needs no file.

The broker asks for a status about once a minute and retries a pending file after five minutes. To inspect a job sooner, set `job` to its ID and run the second command. Leave out `--refresh` to see the saved report offline. If you see `status request failed`, the report on screen may be old. Check the connection and refresh again before deciding.

```sh
hearthd peer publications --config guild.toml "$peer"
hearthd peer publications --config guild.toml "$peer" "$job" --refresh
```

- A different file, a changed list or a missing paid text opens a case. So does a job still open after 90 days or a missing publication at its deadline. While the final status is unavailable, new work pauses. A timely report or correction can still be checked after a restart. An unavailable file host leaves the check pending.
- For Zenodo or `check_publications = false`, the operator checks the report. Check anonymous access, the revision on the default branch where applicable, the promised license, the whole SHA-256 and each part's size and SHA-256 in order. Failed shards leave gaps in the numbering.
- Use the displayed version in `hearthd peer decide-publication --config guild.toml "$peer" "$job" "$version" confirm`. Use `reject` to open a case. After investigating a case, use `close-case` to dismiss it. If the version changed, read the report again.
- A publication case stops new work for that peer. Existing leases and payments continue. Before removing a peer, set `closing = true`, restart and finish the [account and publication checks](../README.md#run-a-guild).

Applications using [`serve`](../crates/hearth-daemon/src/http.rs) get the same checks. [`with_peer_limit`](../crates/hearth-daemon/src/broker/relay.rs) can enable borrowing or lower a configured limit. Applications carrying leases themselves with only `hold_foreign_lease` and `record_delivery` must keep the signed manifest and outputs and follow publication themselves.
