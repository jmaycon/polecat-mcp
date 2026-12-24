#!/bin/bash
# Every check. The parts do not depend on each other, so they run side by side.
set -euo pipefail
cd "$(dirname "$0")/.."
bash scripts/test-version.sh
# Docker Hub shows its own copy of this file.
python3 -Ic 'import sys; sys.exit(open("compose.yml").read() not in open("DOCKERHUB.md").read())' || { echo 'DOCKERHUB.md has another compose.yml' >&2; exit 1; }
cargo fmt --check
log=$(mktemp)
trap 'rm -f -- "$log"' EXIT
CARGO_TARGET_DIR=target/clippy cargo clippy --locked --all-targets -- -D warnings > "$log" 2>&1 & lint=$!
failed=
cargo test --locked || failed=1
wait "$lint" || { failed=1; cat "$log" >&2; }
[[ -z $failed ]]
