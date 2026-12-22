#!/usr/bin/env bash
# Type-check, run Rust tests and the headless TSX suite.
set -euo pipefail
cd "$(dirname "$0")/.."
nsh check
nsh test
