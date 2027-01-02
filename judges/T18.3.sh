#!/usr/bin/env bash
# Verification for T18.3: bim-wasm 12-float material buffer & web-viewport ACES, linear->sRGB,
# sky dome gradient, terrain horizon fade, triplanar procedural PBR & progressive soft shadows.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
[ -d .oracles/node/node_modules/playwright-core ] || fail "playwright-core oracle missing (run loop/setup.sh)"
[ -x "${CHROME_BIN:-}" ] || command -v google-chrome-stable >/dev/null || command -v google-chrome >/dev/null || command -v chromium >/dev/null || fail "Google Chrome not installed"

cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"

bash packages/bim-wasm/build.sh >/dev/null || fail "packages/bim-wasm/build.sh failed"
npm run build --silent --workspace packages/web-viewport >/dev/null || fail "npm run build -w packages/web-viewport failed"

tmp=$(mktemp -d -t judge-t183-XXXXXX)
trap 'rm -rf "$tmp"' EXIT

node judges/T18.3/check.mjs "$bim" "$tmp"
"$py" -I -B judges/T18.3/compare.py "$tmp"
echo "T18.3 judge: all checks passed"
