#!/usr/bin/env bash
# Run a complete job through real binaries: a Guild with one requester and two
# workers, from key generation to a settled escrow.
#
#   scripts/smoke.sh         placeholder output, on any machine, in 15 seconds
#   scripts/smoke.sh --mlx   scored answers from a real model, in a minute
#
# With --mlx it needs Apple silicon, uv, and a connection to Hugging Face. The
# first run downloads about 800 MB to target/smoke-mlx, or to the absolute path
# in $HEARTH_WORKER_DATA. Everything else is deleted at the end.
set -euo pipefail
cd "$(dirname "$0")/.."

case "${1-}" in
  "") mode=dry-run worker=worker.toml ;;
  --mlx) mode=mlx worker=worker-mlx.toml ;;
  *)
    echo "usage: scripts/smoke.sh [--mlx]" >&2
    exit 2
    ;;
esac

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
worker_data=${HEARTH_WORKER_DATA:-$target/smoke-mlx}
export HEARTH_BROKER="http://127.0.0.1:$port"
export HEARTH_IDENTITY="$work/alice.key"
export RUST_LOG=${RUST_LOG:-warn}

submit() { hearth submit "$1" | awk 'NR == 1 { print $1 }'; }

# The example job, cut down to 24 questions with small answers, some of which the
# model gets right. The broker downloads the dataset for the full job; the
# questions then go where the broker and the workers keep checked files.
prepare_mlx_job() {
  local example=$work/example.toml datasets=$work/guild-data/datasets full sha256
  sed 's/github:sodeyama/github:alice/' examples/gsm-hard-mlx.hearth.toml >"$example"
  full=$(submit "$example")
  hearth cancel "$full" >/dev/null
  grep -m 24 -E '"target":[0-9]{1,2}\.0\}$' "$datasets"/*.jsonl >"$work/subset.jsonl"
  sha256=$(shasum -a 256 "$work/subset.jsonl" | cut -d ' ' -f 1)
  mkdir -p "$worker_data/datasets"
  cp "$work/subset.jsonl" "$datasets/$sha256.jsonl"
  cp "$work/subset.jsonl" "$worker_data/datasets/$sha256.jsonl"
  sed -e 's/^name = .*/name = "smoke"/' \
    -e "s/^dataset_sha256 = .*/dataset_sha256 = \"$sha256\"/" \
    -e 's/^dataset_items = .*/dataset_items = 24/' \
    -e 's/^max_tokens = .*/max_tokens = 300/' \
    -e 's/^shard_size = .*/shard_size = 12/' \
    -e 's/^spot_check_rate = .*/spot_check_rate = 1.0/' \
    "$example" >"$work/job.toml"
}

echo "== Found the Guild"
runtime=$(sed -n 's/^reference = //p' "examples/$worker")
# Nothing is really published, so the operator confirms instead of the broker.
sed -e "s/127.0.0.1:7717/127.0.0.1:$port/" \
  -e "s#^approved_runtimes = \[#&$runtime,#" \
  -e "s/^check_publications = true/check_publications = false/" \
  examples/guild.toml >"$work/guild.toml"
for name in alice bob carol; do
  key=$(hearth keygen --handle "github:$name" --guild "$guild" --out "$work/$name.key" 2>/dev/null)
  hearthd member add --config "$work/guild.toml" "github:$name" "$key"
  mkdir "$work/$name"
  sed -e "s/127.0.0.1:7717/127.0.0.1:$port/" -e "s#worker.key#../$name.key#" \
    -e "s#\"worker-data\"#\"$worker_data\"#" "examples/$worker" >"$work/$name/worker.toml"
done
if [ "$mode" = mlx ]; then hearthd runtime install --config "$work/bob/worker.toml"; fi
hearthd broker --config "$work/guild.toml" &
broker_pid=$!
for _ in $(seq 50); do
  hearth balance >/dev/null 2>&1 && break
  sleep 0.1
done

echo "== Submit a job"
if [ "$mode" = mlx ]; then
  prepare_mlx_job
  lines=96 shards=2 earned=0.40
else
  sed 's/github:sodeyama/github:alice/' examples/dry-run.hearth.toml >"$work/job.toml"
  lines=1319 shards=4 earned=2.00
fi
job=$(submit "$work/job.toml")

echo "== Bob runs the shards and Carol audits them"
hearthd worker --drain --config "$work/bob/worker.toml"
hearthd worker --drain --config "$work/carol/worker.toml"

echo "== Fetch the artifact"
for _ in $(seq 30); do # assembled by the broker's next housekeeping round
  hearth fetch "$job" --out "$work/artifact.jsonl" 2>/dev/null && break
  sleep 1
done
[ "$(wc -l <"$work/artifact.jsonl")" -eq "$lines" ]
if [ "$mode" = mlx ]; then # a verifier that always gives one verdict is broken
  right=$(grep -c '"passed":true' "$work/artifact.jsonl" || true)
  wrong=$(grep -c '"passed":false' "$work/artifact.jsonl" || true)
  echo "$right answers are right and $wrong are wrong"
  # One per line, because `set -e` ignores a failure on the left of &&.
  [ "$right" -gt 0 ]
  [ "$wrong" -gt 0 ]
  [ $((right + wrong)) -eq "$lines" ]
fi

echo "== Publish and settle"
hearth publish "$job" --file "$work/artifact.jsonl" --revision "$(printf '%040d' 0)" >/dev/null
hearthd publication confirm --config "$work/guild.toml" "$job" >/dev/null
status=$(hearth status "$job")
members=$(hearthd member list --config "$work/guild.toml")
printf '%s\n' "$status" "$members"
grep -q "Settled" <<<"$status"
grep -q "$shards verified ($shards audited)" <<<"$status"
[ "$(grep -c "balance=$earned" <<<"$members")" -eq 2 ]

echo "== OK"
