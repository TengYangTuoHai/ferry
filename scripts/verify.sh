#!/usr/bin/env bash
# Type-check, run Rust tests and the headless TSX suite.
set -euo pipefail
cd "$(dirname "$0")/.."

# Keep tests away from the developer's real hosts, credentials and transfer
# queue. Respect an explicit FERRY_DATA_DIR when one is already set.
if [[ -z "${FERRY_DATA_DIR:-}" ]]; then
  FERRY_DATA_DIR="$(mktemp -d "${TMPDIR:-/tmp}/ferry-test-data.XXXXXX")"
  export FERRY_DATA_DIR
  trap 'rm -rf "$FERRY_DATA_DIR"' EXIT
fi

nsh check
nsh test
