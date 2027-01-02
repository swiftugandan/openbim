#!/usr/bin/env bash
# Verification for T29.1: bim-wasm schema 4 canonical instanced views, undo/redo, setPhase,
# spatialQuery, diagnostics, unified 1-to-N composeSheet (Uint8Array + built-in/injected fonts),
# all 6 solve engines, routeSystem("all"), exportModel("gbxml"), importIfc, and the stateless
# compute Web Worker bridge (no SharedArrayBuffer / no COOP-COEP) verified in Playwright.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.build/judges}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
[ -f packages/bim-wasm/build.sh ] || fail "packages/bim-wasm/build.sh missing"
bash packages/bim-wasm/build.sh >/dev/null || fail "packages/bim-wasm/build.sh failed"
for d in pkg-node pkg-web dist; do
  [ -d "packages/bim-wasm/$d" ] || fail "build.sh did not produce packages/bim-wasm/$d"
done
for f in dist/index.js dist/worker.js dist/index.d.ts dist/client.d.ts dist/protocol.d.ts; do
  [ -f "packages/bim-wasm/$f" ] || fail "build.sh did not produce packages/bim-wasm/$f"
done

# Ensure SharedArrayBuffer is NOT used in emitted runtime bundles.
if grep -rn "SharedArrayBuffer" packages/bim-wasm/dist/*.js >/dev/null 2>&1; then
  fail "packages/bim-wasm/dist must not reference SharedArrayBuffer"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

node judges/T29.1/judge.mjs "$CARGO_TARGET_DIR/debug/bim" "$tmp"
node judges/T29.1/browser.mjs "$PWD"

echo "T29.1 PASS"
