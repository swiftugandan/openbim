#!/usr/bin/env bash
# Verification for T14.2: Unified Studio UI (bim-draw 2D viewport, auto-fit,
# full parametric authoring tools, trade panels, responsive layout, axe-core).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
[ -d .oracles/node/node_modules/playwright-core ] || fail "playwright-core oracle missing; run loop/setup.sh"
[ -d .oracles/node/node_modules/@axe-core/playwright ] || fail "@axe-core/playwright oracle missing; run loop/setup.sh"
[ -x "${CHROME_BIN:-}" ] || [ -x "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" ] || command -v google-chrome-stable >/dev/null || command -v google-chrome >/dev/null || command -v chromium >/dev/null || command -v chromium-browser >/dev/null || fail "Google Chrome not installed"
[ -f apps/studio/package.json ] || fail "apps/studio missing"
[ -f packages/bim-wasm/build.sh ] || fail "packages/bim-wasm/build.sh missing"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bash packages/bim-wasm/build.sh >/dev/null || fail "packages/bim-wasm/build.sh failed"
npm run build --silent --workspace packages/web-viewport >/dev/null || fail "npm run build -w packages/web-viewport failed"
rm -rf apps/studio/dist
npm run build --silent --workspace apps/studio >/dev/null || fail "npm run build -w apps/studio failed"
[ -f apps/studio/dist/index.html ] || fail "apps/studio/dist/index.html not built"
exec node judges/T14.2/run.mjs
