#!/usr/bin/env bash
# Run a complete job through real binaries: a Guild with one requester and two
# workers, from key generation to a settled escrow. Takes about 15 seconds and
# leaves nothing behind.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --locked --quiet --bin hearth --bin hearthd
target=$(cargo metadata --format-version 1 --no-deps --locked |
  sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
PATH="$target/debug:$PATH"

work=$(mktemp -d)
broker_pid=
cleanup() {
  if [ -n "$broker_pid" ]; then kill "$broker_pid" 2>/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

port=${HEARTH_SMOKE_PORT:-17717}
guild=guild.tokyo-oss-lab.example
export HEARTH_BROKER="http://127.0.0.1:$port"
export HEARTH_IDENTITY="$work/alice.key"
export RUST_LOG=${RUST_LOG:-warn}
sed "s/127.0.0.1:7717/127.0.0.1:$port/" examples/guild.toml >"$work/guild.toml"
sed 's/github:sodeyama/github:alice/' examples/dry-run.hearth.toml >"$work/job.toml"

echo "== Found the Guild"
for name in alice bob carol; do
  key=$(hearth keygen --handle "github:$name" --guild "$guild" --out "$work/$name.key" 2>/dev/null)
  hearthd member add --config "$work/guild.toml" "github:$name" "$key"
  mkdir "$work/$name"
  sed -e "s/127.0.0.1:7717/127.0.0.1:$port/" -e "s#worker.key#../$name.key#" \
    examples/worker.toml >"$work/$name/worker.toml"
done
hearthd broker --config "$work/guild.toml" &
broker_pid=$!
for _ in $(seq 50); do
  hearth balance >/dev/null 2>&1 && break
  sleep 0.1
done

echo "== Submit a job"
job=$(hearth submit "$work/job.toml" | awk 'NR == 1 { print $1 }')

echo "== Bob runs the shards and Carol audits them"
hearthd worker --drain --config "$work/bob/worker.toml"
hearthd worker --drain --config "$work/carol/worker.toml"

echo "== Fetch the artifact"
for _ in $(seq 30); do # assembled by the broker's next housekeeping round
  hearth fetch "$job" --out "$work/artifact.jsonl" 2>/dev/null && break
  sleep 1
done
[ "$(wc -l <"$work/artifact.jsonl")" -eq 1319 ]

echo "== Publish and settle"
hearth publish "$job" --file "$work/artifact.jsonl" --revision demo-commit >/dev/null
hearthd publication confirm --config "$work/guild.toml" "$job" >/dev/null
status=$(hearth status "$job")
members=$(hearthd member list --config "$work/guild.toml")
printf '%s\n' "$status" "$members"
grep -q "Settled" <<<"$status"
grep -q "4 verified (4 audited)" <<<"$status"
[ "$(grep -c 'balance=2.00' <<<"$members")" -eq 2 ]

echo "== OK"
