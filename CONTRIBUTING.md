# Contributing to Hearth

Thank you for your interest in building a non-token, federated compute commons for open AI research.

## Philosophy

Before proposing a feature or opening a PR, please check it against Hearth's five invariants:

1. **No tokens or financialization.** Mutual credit must remain non-transferable.
2. **No anonymous execution.** Every actor is anchored to an accountable Guild identity.
3. **Open artifacts only.** Private proprietary compute is explicitly out of scope.
4. **Zero arbitrary code on workers.** New capabilities belong in audited, digest-pinned runtime primitives—not arbitrary user scripts.
5. **Simplicity over cleverness.** The protocol should be auditable by a small lab in an afternoon.

## Development Setup

Hearth's control plane and CLI are written in **Rust (Edition 2024)**.

```bash
# Check formatting, lints, and tests; do this before each commit
scripts/check.sh

# Do the same for every commit of your branch, before opening a pull request
scripts/check.sh --commits main

# Build with the oldest supported Rust, after changing dependencies
scripts/check.sh --msrv

# Validate and simulate an example manifest
cargo run --bin hearth -- validate examples/gsm-hard-rlvr.hearth.toml
cargo run --bin hearth -- simulate examples/gsm-hard-rlvr.hearth.toml

# Run a complete job through a real broker and two workers
scripts/smoke.sh

# The same with a real model, on Apple silicon (needs uv, downloads 1.5 GB once)
# or on Linux with an NVIDIA GPU (needs Docker, downloads 12 GB once)
scripts/smoke.sh --gpu

# Repeat the measurements of RFC-0006, after changing how audits score text. The
# first lines of the script say how to run it.
scripts/measure.py
```

## Proposing Protocol Changes

Substantive changes to federation peering, mutual credit decay, verification math, or workload primitives should start as an RFC under `docs/rfcs/` following the structure of `0001-protocol.md`.

## Code Style

- Keep all code, comments, rustdoc strings, and documentation in clear, concise English.
- Prefer strongly typed domain models and explicit error enums (`thiserror`) over stringly-typed errors.
- Every protocol invariant must have unit tests covering both happy paths and adversarial failure modes.
