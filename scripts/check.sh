#!/usr/bin/env bash
# The checks that every commit has to pass.
#
#   scripts/check.sh                  format, lints, and tests of the working tree
#   scripts/check.sh --commits main   the same for every commit since `main`
#   scripts/check.sh --msrv           build with the oldest supported Rust
#
# Everything this creates stays below target/.
set -euo pipefail
cd "$(dirname "$0")/.."

# Joined with && because `set -e` has no effect inside an `if` condition.
check() {
  cargo fmt --all -- --check &&
    cargo clippy --quiet --workspace --all-targets --locked -- -D warnings &&
    (umask 077 && cargo test --quiet --workspace --locked)
}

# Commits are checked in a clone, so uncommitted work is neither touched nor
# mistaken for part of a commit.
check_commits() {
  local commits commit root clone log
  commits=$(git rev-list --reverse "$1..HEAD")
  root=$PWD
  clone=target/check-commits
  [ -d "$clone" ] || git clone --quiet --no-checkout . "$clone"
  cd "$clone"
  git fetch --quiet "$root" HEAD
  log=$(mktemp)
  for commit in $commits; do
    git checkout --quiet --force "$commit"
    if ! check >"$log" 2>&1; then
      cat "$log"
      echo "FAIL $(git log -1 --format='%h %s')"
      rm "$log"
      return 1
    fi
    echo "ok   $(git log -1 --format='%h %s')"
  done
  rm "$log"
}

# The old toolchain goes into its own directory instead of the user's.
check_msrv() {
  local version
  version=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml)
  export RUSTUP_HOME=$PWD/target/msrv/rustup
  rustup toolchain install "$version" --profile minimal --no-self-update
  cargo "+$version" check --workspace --all-targets --locked --target-dir target/msrv/build
}

case "${1-}" in
  "") check ;;
  --commits) check_commits "${2:?name the base, such as main}" ;;
  --msrv) check_msrv ;;
  *)
    echo "usage: scripts/check.sh [--commits <base> | --msrv]" >&2
    exit 2
    ;;
esac
