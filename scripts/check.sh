#!/bin/sh
# Runs every gate that must pass before a commit (see CLAUDE.md).
set -eu
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo build --workspace --quiet
cargo clippy --workspace --all-targets --all-features --quiet -- -D warnings
cargo test --workspace --all-features --quiet
cargo deny --log-level error check
echo "all checks passed"
