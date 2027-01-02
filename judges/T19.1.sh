#!/usr/bin/env bash
# Verification for T19.1: bim-wasm composeSheet/exportModel/routeSystem parity against CLI,
# zero-copy invariants, and Studio multi-view 2D switcher (view-2d-picker) + client-side export-menu.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
export CHROME_BIN="${CHROME_BIN:-/usr/bin/google-chrome-stable}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
[ -d packages/bim-wasm/pkg-node ] || fail "packages/bim-wasm/pkg-node missing (run packages/bim-wasm/build.sh)"
[ -d packages/bim-wasm/pkg-web ] || fail "packages/bim-wasm/pkg-web missing (run packages/bim-wasm/build.sh)"
[ -d apps/studio/dist ] || fail "apps/studio/dist missing (run npm run build -w apps/studio)"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
node judges/T19.1/check.mjs "$CARGO_TARGET_DIR/debug/bim" "$tmp"
