#!/usr/bin/env bash
# Guard: interop crates must stay MIT OR Apache-2.0 with no AGPL workspace deps.
set -euo pipefail
cd "$(dirname "$0")/.."
if command -v python3 >/dev/null 2>&1; then
  exec python3 scripts/check-permissive-crates.py "$@"
fi
exec python scripts/check-permissive-crates.py "$@"
