#!/usr/bin/env bash
# Run a complete job through real binaries: a Guild with one requester and two
# workers, from key generation to a settled escrow.
#
#   scripts/smoke.sh         placeholder output, on any machine, in 15 seconds
#   scripts/smoke.sh --gpu   scored answers from a real model, in five minutes:
#                            audited once by repeating them, once by likelihood
#
# With --gpu it needs a connection to Hugging Face, and either Apple silicon and
# uv, or Linux, an NVIDIA GPU, and Docker. The first run downloads about 1.5 GB
# to target/smoke-gpu, or to the absolute path in $HEARTH_WORKER_DATA, and on
# Linux the image of vLLM. Everything else is deleted at the end.
set -euo pipefail
cd "$(dirname "$0")/.."

case "${1-}" in
  "") mode=dry-run worker=worker.toml ;;
  --gpu)
    mode=gpu worker="worker-cuda.toml"
    if [ "$(uname)" = Darwin ]; then worker="worker-mlx.toml"; fi
    ;;
  *)
    echo "usage: scripts/smoke.sh [--gpu]" >&2
    exit 2
    ;;
esac

if [ -n "${HEARTH_BIN_DIR:-}" ]; then
  if [[ $HEARTH_BIN_DIR != /* || $HEARTH_BIN_DIR == *:* ||
        ! -f $HEARTH_BIN_DIR/hearth || ! -x $HEARTH_BIN_DIR/hearth ||
        ! -f $HEARTH_BIN_DIR/hearthd || ! -x $HEARTH_BIN_DIR/hearthd ]]; then
    echo "HEARTH_BIN_DIR must be an absolute directory containing hearth and hearthd" >&2
    exit 2
  fi
  target=$PWD/target
  PATH="$HEARTH_BIN_DIR:$PATH"
else
  cargo build --locked --quiet --bin hearth --bin hearthd
  target=$(cargo metadata --format-version 1 --no-deps --locked |
    sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
  PATH="$target/debug:$PATH"
fi

work=$(mktemp -d)
broker_pid=
cleanup() {
  if [ -n "$broker_pid" ]; then kill "$broker_pid" 2>/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

port=${HEARTH_SMOKE_PORT:-17717}
guild=guild.tokyo-oss-lab.example
worker_data=${HEARTH_WORKER_DATA:-$target/smoke-gpu}
export HEARTH_BROKER="http://127.0.0.1:$port"
export HEARTH_IDENTITY="$work/alice.key"
export HEARTH_INBOX="$work/inbox"
export RUST_LOG=${RUST_LOG:-warn}

submit() { hearth submit "$1" | awk 'NR == 1 { print $1 }'; }

# The example job, cut down to 12 questions with small answers, some of which the
# model gets right. The broker downloads the dataset for the full job; the
# questions then go where the broker and the workers keep checked files.
prepare_gpu_jobs() {
  local example=$work/example.toml datasets=$work/guild-data/datasets full sha256
  sed 's/github:sodeyama/github:alice/' examples/gsm-hard-small.hearth.toml >"$example"
  full=$(submit "$example")
  hearth cancel "$full" >/dev/null
  grep -m 12 -E '"target":[0-9]{1,2}\.0\}$' "$datasets"/*.jsonl >"$work/subset.jsonl"
  sha256=$(openssl dgst -sha256 -r "$work/subset.jsonl" | cut -d ' ' -f 1)
  mkdir -p "$worker_data/datasets"
  cp "$work/subset.jsonl" "$datasets/$sha256.jsonl"
  cp "$work/subset.jsonl" "$worker_data/datasets/$sha256.jsonl"
  sed -e 's/^name = .*/name = "likelihood"/' \
    -e "s/^dataset_sha256 = .*/dataset_sha256 = \"$sha256\"/" \
    -e 's/^dataset_items = .*/dataset_items = 12/' \
    -e 's/^max_tokens = .*/max_tokens = 300/' \
    -e 's/^shard_size = .*/shard_size = 12/' \
    -e 's/^spot_check_rate = .*/spot_check_rate = 1.0/' \
    "$example" >"$work/likelihood.toml"
  sed -e 's/^name = .*/name = "rerun"/' -e '/^audit = /d' "$work/likelihood.toml" >"$work/rerun.toml"
}

work_as() { hearthd worker --drain --config "$work/$1/worker.toml"; }

# Check, publish, and settle a job that needs no more work.
finish() {
  local name=$1 job=$2 artifact=$work/$1.jsonl right wrong status
  echo "== Fetch the artifact of the $name job, publish it, and settle"
  for _ in $(seq 30); do # assembled by the broker's next housekeeping round
    hearth fetch "$job" --out "$artifact" 2>/dev/null && break
    sleep 1
  done
  [ "$(wc -l <"$artifact")" -eq "$lines" ]
  hearth tui --once --job "$job" | grep -F "Verified $shards/$shards    Audited $shards"
  hearth tui --once | grep -F "Publication report due"
  if [ "$mode" = gpu ]; then # a verifier that always gives one verdict is broken
    right=$(grep -c '"passed":true' "$artifact" || true)
    wrong=$(grep -c '"passed":false' "$artifact" || true)
    echo "$right answers are right and $wrong are wrong"
    # One per line, because `set -e` ignores a failure on the left of &&.
    [ "$right" -gt 0 ]
    [ "$wrong" -gt 0 ]
    [ $((right + wrong)) -eq "$lines" ]
  fi
  hearth publish "$job" --file "$artifact" --revision "$(printf '%040d' 0)" >/dev/null
  hearthd publication confirm --config "$work/guild.toml" "$job" >/dev/null
  status=$(hearth status "$job")
  echo "$status"
  grep -q "Settled" <<<"$status"
  grep -q "$shards verified ($shards audited)" <<<"$status"
  hearth tui --once --job "$job" | grep -F "publication confirmed"
  hearth watch "$job" --jsonl --once | grep -q '"status":"settled"'
}

echo "== Found the Guild"
# Nothing is really published, so the operator confirms instead of the broker.
sed -e "s/127.0.0.1:7717/127.0.0.1:$port/" \
  -e "s/^check_publications = true/check_publications = false/" \
  examples/guild.toml >"$work/guild.toml"
for name in alice bob carol; do
  key=$(hearth keygen --handle "github:$name" --guild "$guild" --out "$work/$name.key" 2>/dev/null)
  hearthd member add --config "$work/guild.toml" "github:$name" "$key"
  mkdir "$work/$name"
  sed -e "s/127.0.0.1:7717/127.0.0.1:$port/" -e "s#worker.key#../$name.key#" \
    -e "s#\"worker-data\"#\"$worker_data\"#" "examples/$worker" >"$work/$name/worker.toml"
done
if [ "$mode" = gpu ]; then hearthd runtime install --config "$work/bob/worker.toml"; fi
hearthd broker --config "$work/guild.toml" &
broker_pid=$!
for _ in $(seq 50); do
  hearth balance >/dev/null 2>&1 && break
  sleep 0.1
done

echo "== Submit"
if [ "$mode" = gpu ]; then
  prepare_gpu_jobs
  jobs="rerun likelihood" lines=48 shards=1 bob=0.60 carol=0.40
else
  sed 's/github:sodeyama/github:alice/' examples/dry-run.hearth.toml >"$work/dry-run.toml"
  jobs=dry-run lines=1319 shards=4 bob=2.00 carol=2.00
fi
for name in $jobs; do submit "$work/$name.toml" >"$work/$name.id"; done
hearth balance --json | grep -q '"ok":true'
hearth tui --once | grep -F "Experiments in progress"
for name in $jobs; do
  job=$(cat "$work/$name.id")
  hearth status "$job" --json | grep -q '"state":"open"'
  hearth tui --once --job "$job" | grep -F "Verified 0/$shards"
done

echo "== Bob runs the shards and Carol audits them"
work_as bob
work_as carol
# Whoever wrote a text may give the second score, once somebody else has scored.
if [ "$mode" = gpu ]; then work_as bob; fi

for name in $jobs; do finish "$name" "$(cat "$work/$name.id")"; done
members=$(hearthd member list --config "$work/guild.toml")
echo "$members"
grep -q "github:bob.*balance=$bob" <<<"$members"
grep -q "github:carol.*balance=$carol" <<<"$members"

echo "== OK"
